//! The desktop's right-click menu.
//!
//! The wallpaper canvas ([`crate::backdrop`]) takes the pointer on the
//! background layer; a right-click on empty desktop arrives here with its
//! output and position and opens this menu there, on a full-output overlay
//! surface (`mandara-desktop-menu`) that exists only while the menu is
//! shown: a click outside closes it, a right-click elsewhere moves it.
//!
//! `[desktop.menu]` picks the look: the ring ([`ring`], the default: icon
//! buttons round the click, a marking-menu drag, an outer ring for "Add
//! widget") or the classic list below. Both show the same items, in the
//! order and with the custom programs set there.
//!
//! * Edit desktop · Add widget ▸ · Show / hide desktop widgets
//! * Change wallpaper… · Next wallpaper (with a slideshow or its folder)
//! * Themes & looks… · Display settings…
//! * Open terminal · Take screenshot
//! * Mandara Studio…
//!
//! The menu card is chromatic glass (the frame colour, a faint vertical
//! sheen, the 1 px specular rim and a soft elevation) that springs open
//! from the click; rows tint toward the accent in OKLCH on hover or with
//! the arrow keys, keybinds and values sit right-aligned, and "Add widget"
//! opens a flyout beside it (to the reading side, flipped near an edge).
//! The rows, their renderer and the placement are shared with desktop edit
//! mode's own menus ([`crate::desktop_edit`]).

use std::rc::Rc;
use std::time::Duration;

use gpui::layer_shell::{Anchor, KeyboardInteractivity, Layer};
use gpui::{
    App, AppContext as _, Context, Div, FocusHandle, FontWeight, Global, InteractiveElement, IntoElement, KeyDownEvent, MouseButton, MouseDownEvent, ParentElement, Render, ScrollHandle, SharedString,
    StatefulInteractiveElement, Styled, Window, WindowHandle, div, prelude::FluentBuilder as _, px,
};
use mandara_config::ShellConfig;
use mandara_config::compositor::BindAction;
use mandara_config::desktop_menu::{MenuItem, MenuItemId, MenuStyle};
use mandara_core::{FrameClock, SpringConfig, SpringValue, SurfaceRole, ToGpui};
use mandara_i18n::{t, tf, tk};
use mandara_theme::{Color, MandaraPalette};

use crate::glass::ReadOn as _;
use crate::glass::Bodied as _;
use crate::bidi::Bidi as _;
use crate::icons::icon;
use crate::kit::text;
use crate::plugins::dock::sheet::Sheet;
use crate::plugins::panel_fx::{ANGLE_DOWN_DEG, elevation, readable, rim};
use crate::state::{config, update_config};

pub mod ring;
pub mod ring_geom;

// ── Metrics ──────────────────────────────────────────────────────────────

/// Main card and flyout widths.
pub fn menu_w() -> f32 {
    crate::m3::or(300.0, 304.0)
}
pub fn sub_w() -> f32 {
    crate::m3::or(244.0, 256.0)
}
/// Row height, card padding, separator band and corner radii.
fn row_h() -> f32 {
    crate::m3::or(32.0, 38.0)
}
fn pad() -> f32 {
    crate::m3::or(6.0, 8.0)
}
fn sep_h() -> f32 {
    crate::m3::or(9.0, 13.0)
}
fn radius() -> f32 {
    crate::m3::or(14.0, 18.0)
}
fn row_radius() -> f32 {
    crate::m3::or(9.0, 12.0)
}
/// Inner row padding, icon-label gap and glyph size.
fn row_pad() -> f32 {
    crate::m3::or(10.0, 12.0)
}
fn row_gap() -> f32 {
    crate::m3::or(10.0, 12.0)
}
fn glyph_px() -> f32 {
    crate::m3::or(15.0, 18.0)
}
/// Distance from the pointer, and least distance from the screen edges.
const POINTER_GAP: f32 = 2.0;
const EDGE: f32 = 8.0;
/// Gap between the card and its flyout.
const SUB_GAP: f32 = 4.0;
/// Key caps of a shortcut hint: height, padding, radius, gap.
const KEY_H: f32 = 18.0;
const KEY_PAD: f32 = 5.0;
const KEY_RADIUS: f32 = 5.0;
const KEY_GAP: f32 = 3.0;
/// Hairline separators and key caps (alpha of the on-surface colour).
const DIVIDER_ALPHA: f32 = 0.08;
const KEY_ALPHA: f32 = 0.07;
/// Secondary text: hints and disabled rows.
const HINT_ALPHA: f32 = 0.62;
const DISABLED_ALPHA: f32 = 0.42;
/// OKLCH mix of the accent into the glass under a hovered row.
const HOVER_TINT: f32 = 0.16;
/// The glass: opacity and the sheen's lightness lift / drop.
const GLASS_ALPHA: f32 = 0.96;
const SHEEN: (f32, f32) = (0.022, -0.006);
/// Opening choreography: the card slides this far from the pointer as it
/// springs open; the flyout rises from this opacity.
const OPEN_SLIDE: f32 = 8.0;
const OPEN_SPRING: SpringConfig = SpringConfig::new(520.0, 34.0, 1.0);
const SUB_SPRING: SpringConfig = SpringConfig::new(640.0, 40.0, 1.0);
/// The snipping tool captures the screen as it opens: the menu's surface
/// must be gone by then.
const SCREENSHOT_SETTLE: Duration = Duration::from_millis(160);

// ── Model ────────────────────────────────────────────────────────────────

/// A widget the menus can add: a desktop widget kind of the plugin
/// registry, by key (`plugin/id`, [`mandara_plugins::DesktopWidgetType::key`],
/// or `plugin/style` for one style of a family).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct NewWidget(pub String);

impl NewWidget {
    /// The widgets this kind adds (none when its plugin went away).
    pub fn make(&self, cx: &App) -> Vec<mandara_config::desktop_widgets::DesktopWidget> {
        let made = cx.try_global::<mandara_plugins::PluginRegistry>().and_then(|r| r.make_desktop_widgets(&self.0));
        if made.is_none() {
            tracing::warn!(kind = %self.0, "no desktop widget kind or style by this id; nothing added");
        }
        made.unwrap_or_default()
    }
}

/// A bundled icon by name (a plugin's choice), `package` when unknown.
pub fn icon_named(name: &str) -> &'static str {
    crate::icons::ICON_NAMES.iter().find(|n| **n == name).copied().unwrap_or("package")
}

/// A widget kind's name in the interface language (built-ins through the
/// catalogs; a third-party plugin's own words as they are).
pub fn widget_type_name(t: &mandara_plugins::DesktopWidgetType, cx: &App) -> String {
    let builtin = cx.try_global::<mandara_plugins::PluginRegistry>().and_then(|r| r.get(&t.plugin)).is_none_or(|f| f.manifest.origin == mandara_plugins::PluginOrigin::Builtin);
    if builtin { mandara_i18n::tr(&t.name) } else { t.name.clone() }
}

/// What a menu row does.
#[derive(Clone, Debug, PartialEq)]
pub enum Action {
    EditDesktop,
    /// Opens the "Add widget" flyout.
    AddMenu,
    /// Opens one shelf of "Add widget" (the ring's next level).
    AddShelf(AddCategory),
    Add(NewWidget),
    ChangeWallpaper,
    NextWallpaper,
    ToggleWidgets,
    Themes,
    Displays,
    Terminal,
    Screenshot,
    Studio,
    // Edit mode: one widget.
    Remove(String),
    Duplicate(String),
    Hide(String),
    /// Shows the widget on one output only (`None`: on every one).
    ShowOn(String, Option<String>),
    WidgetSettings,
    /// Opens a system monitor's list of readings.
    Readings(String),
    /// Switches one reading of a system monitor on or off.
    ToggleReading(String, mandara_config::desktop_widgets::MonitorRow),
    /// A custom item: its program and arguments, run directly.
    Custom(Vec<String>),
}

/// What sits right-aligned on a row.
#[derive(Clone, Debug, PartialEq)]
pub enum Hint {
    /// A keybind, one cap per key.
    Keys(Vec<SharedString>),
    /// A value (an interval, a count, a display).
    Text(SharedString),
}

/// One menu row. Rows of different `group`s get a hairline between them.
#[derive(Clone, Debug)]
pub struct Entry {
    pub action: Action,
    pub label: SharedString,
    pub icon: &'static str,
    pub hint: Option<Hint>,
    pub submenu: bool,
    pub danger: bool,
    pub enabled: bool,
    pub group: u8,
}

pub fn entry(group: u8, icon: &'static str, label: impl Into<SharedString>, action: Action) -> Entry {
    Entry { action, label: label.into(), icon, hint: None, submenu: false, danger: false, enabled: true, group }
}

impl Entry {
    pub fn hint(mut self, hint: Option<Hint>) -> Self {
        self.hint = hint;
        self
    }
    pub fn submenu(mut self) -> Self {
        self.submenu = true;
        self
    }
    pub fn danger(mut self) -> Self {
        self.danger = true;
        self
    }
    pub fn enabled(mut self, on: bool) -> Self {
        self.enabled = on;
        self
    }
}

/// The keys of the first keybind running `mandara msg <command>…`, for
/// the row's hint.
fn keys_for(cfg: &ShellConfig, command: &str) -> Option<Hint> {
    keys_where(cfg, |a| matches!(a, BindAction::Mandara(words) if words.trim() == command || words.trim().starts_with(&format!("{command} "))))
}

/// The keys of the first keybind whose action passes `want`.
fn keys_where(cfg: &ShellConfig, want: impl Fn(&BindAction) -> bool) -> Option<Hint> {
    let bind = cfg.compositor.keybinds.iter().find(|b| want(&b.action))?;
    let mut keys: Vec<SharedString> = bind.mods.iter().map(|m| mod_label(m).into()).collect();
    let key = bind.key.trim();
    keys.push(if key.chars().count() == 1 { key.to_uppercase().into() } else { key.to_string().into() });
    Some(Hint::Keys(keys))
}

/// A modifier as printed on a key cap.
fn mod_label(m: &str) -> String {
    match m.trim().to_ascii_lowercase().as_str() {
        "super" | "win" | "logo" | "mod4" => t("Super").to_string(),
        "ctrl" | "control" => t("Ctrl").to_string(),
        "alt" | "mod1" => t("Alt").to_string(),
        "shift" => t("Shift").to_string(),
        other => other.to_string(),
    }
}

/// The desktop menu's rows for a right-click on `output`: the items of
/// `[desktop.menu]` that are on, in their order, each where it applies
/// ("Show / hide desktop widgets" with widgets to hide, "Next wallpaper"
/// with a slideshow or its folder).
pub fn desktop_entries(cfg: &ShellConfig, output: &str) -> Vec<Entry> {
    let items = cfg.desktop.menu.items();
    let mut out = Vec::with_capacity(items.len());
    for item in items.iter().filter(|i| i.enabled) {
        if let Some(e) = item_entry(cfg, output, item) {
            out.push(e);
        }
    }
    out
}

/// An item's icon and name whatever the desktop's state (Studio's list
/// of items): the name in the interface language.
pub fn item_face(item: &MenuItem) -> (&'static str, String) {
    let (icon, label) = match item.id {
        MenuItemId::EditDesktop => ("pencil", t("Edit desktop")),
        MenuItemId::AddWidget => ("plus", t("Add widget")),
        MenuItemId::ToggleWidgets => ("eye-off", t("Show / hide desktop widgets")),
        MenuItemId::ChangeWallpaper => ("image", t("Change wallpaper…")),
        MenuItemId::NextWallpaper => ("skip", t("Next wallpaper")),
        MenuItemId::Themes => ("droplet", t("Themes & looks…")),
        MenuItemId::Displays => ("monitor", t("Display settings…")),
        MenuItemId::Terminal => ("terminal", t("Open terminal")),
        MenuItemId::Screenshot => ("crop", t("Take screenshot")),
        MenuItemId::Studio => ("sliders", t("Mandara Studio…")),
        MenuItemId::Custom => return (icon_named(&item.icon), item.label.trim().to_string()),
        MenuItemId::Unknown => ("package", ""),
    };
    (icon, label.to_string())
}

/// One `[desktop.menu]` item's row (`None` where it doesn't apply).
pub fn item_entry(cfg: &ShellConfig, output: &str, item: &MenuItem) -> Option<Entry> {
    let w = &cfg.wallpaper;
    let widgets = &cfg.desktop.widgets;
    Some(match item.id {
        MenuItemId::EditDesktop => entry(0, "pencil", t("Edit desktop"), Action::EditDesktop).hint(keys_for(cfg, "desktop edit")),
        MenuItemId::AddWidget => entry(0, "plus", t("Add widget"), Action::AddMenu).submenu(),
        MenuItemId::ToggleWidgets => {
            let count = widgets.items.iter().filter(|i| i.enabled).count();
            if count == 0 {
                return None;
            }
            let (icon, label) = if widgets.hidden { ("eye", t("Show desktop widgets")) } else { ("eye-off", t("Hide desktop widgets")) };
            entry(0, icon, label, Action::ToggleWidgets).hint(Some(Hint::Text(count.to_string().into())))
        }
        MenuItemId::ChangeWallpaper => entry(1, "image", t("Change wallpaper…"), Action::ChangeWallpaper).hint(keys_for(cfg, "wallpaper picker")),
        MenuItemId::NextWallpaper => {
            if !w.slideshow.enabled && w.slideshow.directory.trim().is_empty() {
                return None;
            }
            let every = w.slideshow.enabled.then(|| Hint::Text(tf("every {n} min", &[("n", &w.slideshow.interval_minutes)]).into()));
            entry(1, "skip", t("Next wallpaper"), Action::NextWallpaper).hint(every)
        }
        MenuItemId::Themes => entry(2, "droplet", t("Themes & looks…"), Action::Themes).hint(keys_for(cfg, "studio themes")),
        MenuItemId::Displays => entry(2, "monitor", t("Display settings…"), Action::Displays).hint((!output.is_empty()).then(|| Hint::Text(crate::bidi::ltr_isolate(output).into()))),
        MenuItemId::Terminal => {
            let terminal = cfg.apps.terminal_command();
            let program = terminal.as_deref().and_then(|c| c.split_whitespace().next());
            let keys = keys_where(cfg, |a| matches!(a, BindAction::Spawn(cmd) if program.is_some() && cmd.split_whitespace().next() == program));
            entry(3, "terminal", t("Open terminal"), Action::Terminal).hint(keys).enabled(terminal.is_some())
        }
        MenuItemId::Screenshot => entry(3, "crop", t("Take screenshot"), Action::Screenshot).hint(keys_for(cfg, "screenshot")),
        MenuItemId::Studio => entry(4, "sliders", t("Mandara Studio…"), Action::Studio).hint(keys_where(cfg, |a| matches!(a, BindAction::Mandara(w) if w.trim() == "studio"))),
        MenuItemId::Custom => {
            let (program, args) = item.argv()?;
            let mut argv = Vec::with_capacity(args.len() + 1);
            argv.push(program.to_string());
            argv.extend(args.iter().cloned());
            entry(5, icon_named(&item.icon), item.label.trim().to_string(), Action::Custom(argv))
        }
        MenuItemId::Unknown => return None,
    })
}

/// A shelf of the "Add widget" menu: the widget kinds sorted by what they
/// are, so a long list reads in a few groups and the ring can open them a
/// level at a time.
#[derive(Copy, Clone, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum AddCategory {
    Clocks,
    Media,
    System,
    Productivity,
    Weather,
    Decorations,
    Games,
    Faith,
    More,
}

impl AddCategory {
    pub const ALL: [AddCategory; 9] = [AddCategory::Clocks, AddCategory::Media, AddCategory::System, AddCategory::Productivity, AddCategory::Weather, AddCategory::Decorations, AddCategory::Games, AddCategory::Faith, AddCategory::More];

    /// The shelf of a plugin's widgets (third-party ones: More).
    pub fn of(plugin: &str) -> Self {
        match plugin {
            "desktop-clocks" | "desktop-world-clock" | "desktop-countdown" | "desktop-calendar" => AddCategory::Clocks,
            "desktop-now-playing" | "desktop-visualizers" => AddCategory::Media,
            "desktop-monitor" | "desktop-info" | "desktop-identity" => AddCategory::System,
            "desktop-productivity" => AddCategory::Productivity,
            "desktop-weather" | "desktop-sky" => AddCategory::Weather,
            "desktop-decorations" | "desktop-fun" => AddCategory::Decorations,
            "sudoku" | "2048" | "picture-puzzle" | "number-slide" | "minesweeper" => AddCategory::Games,
            "jannah" | "hadith" | "quran" | "prayer-times" => AddCategory::Faith,
            _ => AddCategory::More,
        }
    }

    /// English name (`tk` text).
    pub fn title(self) -> &'static str {
        match self {
            AddCategory::Clocks => tk("Clocks & time"),
            AddCategory::Media => tk("Music & visualizers"),
            AddCategory::System => tk("System & shortcuts"),
            AddCategory::Productivity => tk("Productivity"),
            AddCategory::Weather => tk("Weather & sky"),
            AddCategory::Decorations => tk("Decorations & fun"),
            AddCategory::Games => tk("Games"),
            AddCategory::Faith => tk("Faith"),
            AddCategory::More => tk("More widgets"),
        }
    }

    /// Its icon (each shelf its own).
    pub fn icon(self) -> &'static str {
        match self {
            AddCategory::Clocks => "clock",
            AddCategory::Media => "music",
            AddCategory::System => "cpu",
            AddCategory::Productivity => "list-check",
            AddCategory::Weather => "cloud-sun",
            AddCategory::Decorations => "brush",
            AddCategory::Games => "dice",
            AddCategory::Faith => "crescent",
            AddCategory::More => "package",
        }
    }
}

/// The icon a widget kind shows in the menus. A plugin picks one per kind
/// and several share it (four clocks, two music notes, two gauges); these
/// keep every built-in kind's icon its own, so the menu reads at a glance.
pub fn widget_menu_icon(t: &mandara_plugins::DesktopWidgetType) -> &'static str {
    match (t.plugin.as_str(), t.id.as_str()) {
        ("desktop-clocks", "minimal") => "clock-digital",
        ("desktop-now-playing", "vinyl") => "vinyl",
        ("desktop-monitor", "column") => "cpu",
        ("desktop-info", "glance") => "info",
        ("desktop-countdown", "days") => "hourglass",
        _ => icon_named(&t.icon),
    }
}

/// Above this many widget kinds the ring sorts them into shelves (an outer
/// ring of shelves, each opening its widgets); fewer go on one ring.
pub const FLAT_ADD_MAX: usize = 10;

/// The "Add widget" kinds that are on, each with its shelf, in shelf order
/// (registration order within one).
pub fn add_rows<'a>(kinds: impl Iterator<Item = &'a mandara_plugins::DesktopWidgetType>, name: impl Fn(&mandara_plugins::DesktopWidgetType) -> String) -> Vec<(AddCategory, Entry)> {
    let mut rows: Vec<(AddCategory, Entry)> = kinds
        .filter(|t| t.menu)
        .map(|t| {
            let cat = AddCategory::of(&t.plugin);
            (cat, entry(cat as u8, widget_menu_icon(t), name(t), Action::Add(NewWidget(t.key()))))
        })
        .collect();
    rows.sort_by_key(|(cat, _)| *cat);
    rows
}

/// The ring's "Add widget" levels from [`add_rows`]: one pearl per shelf
/// with its widgets (a shelf of one is that widget itself), or every widget
/// as a pearl when there are only a few.
pub fn add_levels(rows: Vec<(AddCategory, Entry)>) -> Vec<(Entry, Vec<Entry>)> {
    if rows.len() <= FLAT_ADD_MAX {
        return rows.into_iter().map(|(_, e)| (e, Vec::new())).collect();
    }
    let mut out: Vec<(Entry, Vec<Entry>)> = Vec::new();
    let mut shelf: Option<AddCategory> = None;
    for (cat, e) in rows {
        if shelf != Some(cat) {
            shelf = Some(cat);
            out.push((entry(cat as u8, cat.icon(), t(cat.title()), Action::AddShelf(cat)).submenu(), Vec::new()));
        }
        if let Some((_, kids)) = out.last_mut() {
            kids.push(e);
        }
    }
    for node in &mut out {
        if node.1.len() == 1
            && let Some(only) = node.1.pop()
        {
            node.0 = only;
        }
    }
    out
}

/// The kinds of widget the menus can add, from the plugins that are on.
fn add_kinds(cx: &App) -> Vec<(AddCategory, Entry)> {
    let Some(r) = cx.try_global::<mandara_plugins::PluginRegistry>() else { return Vec::new() };
    let cfg = crate::state::config(cx).read(cx).snapshot();
    add_rows(r.enabled_desktop_widgets(&cfg.plugins), |t| widget_type_name(t, cx))
}

/// The "Add widget" rows of the lists (the classic menu's flyout, edit
/// mode's popup): every widget kind, a hairline between shelves.
pub fn add_entries(cx: &App) -> Vec<Entry> {
    add_kinds(cx).into_iter().map(|(_, e)| e).collect()
}

/// The ring's "Add widget" levels ([`add_levels`]).
pub fn add_tree(cx: &App) -> Vec<(Entry, Vec<Entry>)> {
    add_levels(add_kinds(cx))
}

/// Card height of `entries`.
pub fn height(entries: &[Entry]) -> f32 {
    let seps = entries.windows(2).filter(|w| w[0].group != w[1].group).count() as f32;
    pad() * 2.0 + entries.len() as f32 * row_h() + seps * sep_h()
}

/// The most of a menu a display `screen_h` high has room for; the rest
/// scrolls.
pub fn room(screen_h: f32) -> f32 {
    (screen_h - 2.0 * EDGE).max(row_h())
}

/// Scrolls row `i` of a menu into view.
fn reveal(scroll: &ScrollHandle, entries: &[Entry], i: Option<usize>) {
    if let Some(i) = i {
        scroll.scroll_to_item(i + entries.windows(2).take(i).filter(|w| w[0].group != w[1].group).count());
    }
}

/// Top of row `i` inside its card.
pub fn row_top(entries: &[Entry], i: usize) -> f32 {
    let seps = entries.windows(2).take(i).filter(|w| w[0].group != w[1].group).count() as f32;
    pad() + i as f32 * row_h() + seps * sep_h()
}

/// Where a `w × h` card opens for a pointer at `at` on a `screen`: below
/// and to the reading side of the pointer, flipped where it would leave
/// the screen (`up` prefers above). Returns the top-left and whether it
/// opens downward.
pub fn place(at: (f32, f32), (w, h): (f32, f32), screen: (f32, f32), rtl: bool, up: bool) -> ((f32, f32), bool) {
    let (sw, sh) = screen;
    let after = at.0 + POINTER_GAP;
    let before = at.0 - POINTER_GAP - w;
    let x = if rtl {
        if before >= EDGE { before } else { after }
    } else if after + w <= sw - EDGE {
        after
    } else {
        before
    };
    let below = at.1 + POINTER_GAP;
    let above = at.1 - POINTER_GAP - h;
    let down = if up { above < EDGE } else { below + h <= sh - EDGE || above < EDGE };
    let y = if down { below } else { above };
    let clamp = |v: f32, len: f32, total: f32| v.min(total - EDGE - len).max(EDGE);
    ((clamp(x, w, sw), clamp(y, h, sh)), down)
}

/// Where the flyout of the row at `row_y` (screen px) of a card at `card_x`
/// sits: beside the card on the reading side, flipped near an edge.
pub fn place_sub(card_x: f32, row_y: f32, (w, h): (f32, f32), screen: (f32, f32), rtl: bool) -> (f32, f32) {
    let right = card_x + menu_w() + SUB_GAP;
    let left = card_x - SUB_GAP - w;
    let x = if rtl {
        if left >= EDGE { left } else { right }
    } else if right + w <= screen.0 - EDGE {
        right
    } else {
        left
    };
    let y = (row_y - pad()).min(screen.1 - EDGE - h).max(EDGE);
    (x.min(screen.0 - EDGE - w).max(EDGE), y)
}

// ── Rendering (shared with edit mode) ────────────────────────────────────

/// Picks / hovers row `i` of a menu.
pub type OnRow<V> = Rc<dyn Fn(&mut V, usize, &mut Window, &mut Context<V>)>;
pub type OnHover<V> = Rc<dyn Fn(&mut V, usize, &mut Context<V>)>;

/// The glass a menu card sits on.
pub fn glass(palette: &MandaraPalette) -> Color {
    if crate::m3::on() {
        return crate::m3::menu_fill(palette);
    }
    crate::shell::frame_color(palette).with_alpha(GLASS_ALPHA)
}

/// A menu card (glass, sheen, specular rim, elevation at openness `p`)
/// with its rows; the caller positions it. `key` keeps element ids apart
/// when two cards are shown (a flyout). One taller than `most` scrolls.
#[allow(clippy::too_many_arguments)]
pub fn card<V: 'static>(key: &'static str, entries: &[Entry], hover: Option<usize>, (width, most): (f32, f32), scroll: &ScrollHandle, p: f32, palette: &MandaraPalette, behind: Option<&crate::glass::Behind>, cx: &mut Context<V>, on_pick: OnRow<V>, on_hover: OnHover<V>) -> Div {
    let base = glass(palette);
    let (lift, drop) = if crate::m3::on() { (0.0, 0.0) } else { SHEEN };
    let mut shadow = elevation(palette, p);
    if behind.is_none() && !crate::m3::on() {
        shadow.extend(rim(palette));
    }
    let whole = height(entries);
    let mut list = div().id((key, usize::MAX)).size_full().flex().flex_col().when(whole > most, |el| el.overflow_y_scroll().track_scroll(scroll).scroll_fade(px(row_h() / 2.0)));
    for (i, e) in entries.iter().enumerate() {
        if i > 0 && entries[i - 1].group != e.group {
            list = list.child(div().flex_none().h(px(sep_h())).flex().items_center().px(px(row_pad())).child(div().w_full().h(px(1.0)).bg(palette.on_surface.with_alpha(DIVIDER_ALPHA).hsla())));
        }
        list = list.child(row(key, i, e, hover == Some(i), behind.is_some(), palette, cx, on_pick.clone(), on_hover.clone()));
    }
    div()
        .w(px(width))
        .h(px(whole.min(most)))
        .p(px(pad()))
        .rounded(px(crate::style::radius(radius())))
        .bodied(behind, crate::style::radius(radius()), mandara_core::oklab_gradient(ANGLE_DOWN_DEG, base.lighten(lift), base.lighten(drop)))
        .shadow(shadow)
        .overflow_hidden()
        .child(list)
}

#[allow(clippy::too_many_arguments)]
fn row<V: 'static>(key: &'static str, i: usize, e: &Entry, hovered: bool, clear: bool, palette: &MandaraPalette, cx: &mut Context<V>, on_pick: OnRow<V>, on_hover: OnHover<V>) -> impl IntoElement {
    let accent = readable(palette.primary, palette);
    let fg = if e.danger { palette.urgent_coral } else { palette.on_surface };
    let material = crate::m3::on();
    let glyph = if e.danger {
        palette.urgent_coral
    } else if material {
        palette.on_surface_variant
    } else if hovered && e.enabled {
        accent
    } else {
        palette.on_surface_variant
    };
    let hot = hovered && e.enabled;
    let wash = if e.danger { palette.urgent_coral } else { accent };
    let tint = if material {
        crate::m3::menu_hover(palette, fg)
    } else if clear { wash.with_alpha(HOVER_TINT) } else { glass(palette).mix(wash, HOVER_TINT).with_alpha(1.0) };
    let hint = e.hint.as_ref().map(|h| hint_el(h, palette));
    div()
        .id((key, i))
        .flex_none()
        .h(px(row_h()))
        .px(px(row_pad()))
        .rounded(px(crate::style::radius(row_radius())))
        .row()
        .items_center()
        .gap(px(row_gap()))
        .when(hot, |el| el.bg(tint.hsla()))
        .when(!e.enabled, |el| el.opacity(DISABLED_ALPHA))
        .when(e.enabled, |el| el.cursor_pointer())
        .on_hover(cx.listener(move |this, h: &bool, _, cx| {
            if *h {
                on_hover(this, i, cx);
            }
        }))
        .when(e.enabled, |el| el.on_click(cx.listener(move |this, _, window, cx| on_pick(this, i, window, cx))))
        .child(icon(e.icon, glyph_px(), glyph))
        .child(div().flex_1().min_w(px(0.0)).truncate().text_color(fg.hsla()).map(|el| if material { crate::m3::menu_text(el) } else { el.text_size(px(text::body())).when(hot, |el| el.font_weight(FontWeight::MEDIUM)) }).child(e.label.clone()))
        .children(hint)
        .when(e.submenu, |el| el.child(icon(crate::bidi::dir_icon("chevron-right"), glyph_px(), if hot && !material { accent } else { palette.on_surface_variant })))
}

pub(super) fn hint_el(h: &Hint, palette: &MandaraPalette) -> gpui::AnyElement {
    let dim = palette.on_surface_variant.with_alpha(HINT_ALPHA);
    match h {
        Hint::Text(s) => div().flex_none().text_size(px(text::label())).text_color(dim.hsla()).font_features(crate::fonts::tabular_nums()).child(s.clone()).into_any_element(),
        Hint::Keys(keys) => div()
            .flex_none()
            .ltr_row()
            .gap(px(KEY_GAP))
            .children(keys.iter().cloned().map(|k| {
                div()
                    .h(px(KEY_H))
                    .px(px(KEY_PAD))
                    .rounded(px(KEY_RADIUS))
                    .bg(palette.on_surface.with_alpha(KEY_ALPHA).hsla())
                    .flex()
                    .items_center()
                    .text_size(px(text::label()))
                    .text_color(dim.hsla())
                    .child(k)
            }))
            .into_any_element(),
    }
}

// ── Running an action ────────────────────────────────────────────────────

/// Runs a desktop-menu action for a right-click at `at` on `output` (of
/// logical size `size`).
pub fn run(action: &Action, output: &str, at: (f32, f32), size: (f32, f32), cx: &mut App) {
    match action {
        Action::EditDesktop => crate::desktop_edit::enter_on(Some(output), cx),
        Action::Add(kind) => crate::desktop_edit::add_at(kind.clone(), output, Some(at), cx),
        Action::ChangeWallpaper => {
            if config(cx).read(cx).get().wallpaper.picker {
                crate::overlays::picker_on(output, Some(size), cx);
                crate::state::shell(cx).update(cx, |s, cx| s.set_wallpaper_picker(true, cx));
            } else {
                crate::state::open_studio_at(Some("wallpaper".into()), cx);
            }
        }
        Action::NextWallpaper => crate::slideshow::advance_logged(cx),
        Action::ToggleWidgets => update_config(cx, |c| c.desktop.widgets.hidden = !c.desktop.widgets.hidden),
        Action::Themes => crate::state::open_studio_at(Some("themes".into()), cx),
        Action::Displays => crate::state::open_studio_at(Some("displays".into()), cx),
        Action::Studio => crate::state::open_studio_at(None, cx),
        Action::Terminal => open_terminal(cx),
        Action::Custom(argv) => spawn_argv(argv),
        Action::Screenshot => {
            cx.spawn(async move |cx| {
                cx.background_executor().timer(SCREENSHOT_SETTLE).await;
                cx.update(|cx| {
                    if let Err(err) = crate::plugins::screenshot::start("region", cx) {
                        tracing::warn!("desktop menu: {err}");
                    }
                });
            })
            .detach();
        }
        Action::AddMenu | Action::AddShelf(_) | Action::Remove(_) | Action::Duplicate(_) | Action::Hide(_) | Action::ShowOn(..) | Action::WidgetSettings | Action::Readings(_) | Action::ToggleReading(..) => {}
    }
}

/// Runs a custom item's program with its arguments, never through a
/// shell, in the home folder.
fn spawn_argv(argv: &[String]) {
    let Some((program, args)) = argv.split_first() else { return };
    use std::os::unix::process::CommandExt as _;
    let mut c = std::process::Command::new(program);
    c.args(args).process_group(0);
    if let Some(home) = std::env::var_os("HOME") {
        c.current_dir(home);
    }
    if let Err(err) = mandara_services::reaper::spawn(&mut c) {
        tracing::warn!("desktop menu: starting {program}: {err}");
    }
}

/// Starts the user's terminal (Studio → Applications, else the first one
/// installed) in the home folder.
fn open_terminal(cx: &mut App) {
    let Some(cmd) = config(cx).read(cx).get().apps.terminal_command() else { return };
    let argv = crate::apps::command_words(&cmd);
    let Some((program, args)) = argv.split_first() else { return };
    use std::os::unix::process::CommandExt as _;
    let mut c = std::process::Command::new(program);
    c.args(args).process_group(0);
    if let Some(home) = std::env::var_os("HOME") {
        c.current_dir(home);
    }
    if let Err(err) = mandara_services::reaper::spawn(&mut c) {
        tracing::warn!("desktop menu: starting {program}: {err}");
    }
}

// ── The menu surface ─────────────────────────────────────────────────────

pub struct DesktopMenu {
    output: String,
    at: (f32, f32),
    /// The output's logical size (the surface's).
    size: (f32, f32),
    entries: Vec<Entry>,
    hover: Option<usize>,
    /// The "Add widget" flyout is open (and the row hovered in it).
    sub: bool,
    sub_hover: Option<usize>,
    sub_open: SpringValue<f32>,
    sub_clock: FrameClock,
    /// Where menus taller than the display are scrolled to.
    scroll: ScrollHandle,
    sub_scroll: ScrollHandle,
    focus: FocusHandle,
    sheet: Sheet,
}

impl DesktopMenu {
    fn add_row(&self) -> Option<usize> {
        self.entries.iter().position(|e| e.action == Action::AddMenu)
    }

    fn pick(&mut self, i: usize, window: &mut Window, cx: &mut Context<Self>) {
        let Some(e) = self.entries.get(i).filter(|e| e.enabled) else { return };
        if e.action == Action::AddMenu {
            self.sub = !self.sub;
            self.sub_hover = self.sub.then_some(0);
            cx.notify();
            return;
        }
        let action = e.action.clone();
        self.finish(action, window, cx);
    }

    fn pick_sub(&mut self, i: usize, window: &mut Window, cx: &mut Context<Self>) {
        if let Some(e) = add_entries(cx).get(i) {
            let action = e.action.clone();
            self.finish(action, window, cx);
        }
    }

    /// Closes the menu, then runs `action`.
    fn finish(&mut self, action: Action, window: &mut Window, cx: &mut Context<Self>) {
        if action == Action::Screenshot {
            // No outro: the capture must not see the menu.
            window.remove_window();
        } else {
            self.sheet.close();
        }
        let (output, at, size) = (self.output.clone(), self.at, self.size);
        cx.defer(move |cx| run(&action, &output, at, size, cx));
        cx.notify();
    }

    fn hover_main(&mut self, i: usize, cx: &mut Context<Self>) {
        if self.hover != Some(i) || self.sub != (Some(i) == self.add_row()) {
            self.hover = Some(i);
            self.sub = Some(i) == self.add_row();
            self.sub_hover = None;
            cx.notify();
        }
    }

    fn key(&mut self, e: &KeyDownEvent, window: &mut Window, cx: &mut Context<Self>) {
        let rtl = crate::bidi::rtl();
        let (open_key, close_key) = if rtl { ("left", "right") } else { ("right", "left") };
        let step = |cur: Option<usize>, n: usize, up: bool| -> Option<usize> {
            if n == 0 {
                return None;
            }
            Some(match (cur, up) {
                (None, false) => 0,
                (None, true) => n - 1,
                (Some(c), false) => (c + 1) % n,
                (Some(c), true) => (c + n - 1) % n,
            })
        };
        let key = e.keystroke.key.as_str();
        match key {
            "escape" if self.sub && self.sub_hover.is_some() => {
                self.sub = false;
                self.sub_hover = None;
            }
            "escape" => self.sheet.close(),
            "up" | "down" if self.sub && self.sub_hover.is_some() => {
                let rows = add_entries(cx);
                self.sub_hover = step(self.sub_hover, rows.len(), key == "up");
                reveal(&self.sub_scroll, &rows, self.sub_hover);
            }
            "up" | "down" => {
                self.hover = step(self.hover, self.entries.len(), key == "up");
                reveal(&self.scroll, &self.entries, self.hover);
                self.sub = false;
            }
            k if k == open_key && self.hover.is_some() && self.hover == self.add_row() => {
                self.sub = true;
                self.sub_hover = Some(0);
            }
            k if k == close_key && self.sub => {
                self.sub = false;
                self.sub_hover = None;
            }
            "enter" | "space" => match (self.sub, self.sub_hover, self.hover) {
                (true, Some(i), _) => return self.pick_sub(i, window, cx),
                (_, _, Some(i)) => return self.pick(i, window, cx),
                _ => {}
            },
            _ => return,
        }
        cx.notify();
    }
}

impl Render for DesktopMenu {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let palette = crate::glass::surface_palette(window, cx);
        let behind = crate::glass::behind_whole(&palette, window, cx);
        let f = crate::fonts::fonts(cx);
        let rtl = crate::bidi::rtl();
        let vp = window.viewport_size();
        let screen = (f32::from(vp.width), f32::from(vp.height));
        let p = self.sheet.step(false, window, cx);
        if self.sheet.gone() {
            return div().into_any_element();
        }
        let most = room(screen.1);
        let h = height(&self.entries).min(most);
        let ((x, y), down) = place(self.at, (menu_w(), h), screen, rtl, false);
        let slide = (1.0 - p.clamp(0.0, 1.0)) * OPEN_SLIDE * if down { -1.0 } else { 1.0 };
        let on_pick: OnRow<Self> = Rc::new(|this, i, window, cx| this.pick(i, window, cx));
        let on_hover: OnHover<Self> = Rc::new(|this, i, cx| this.hover_main(i, cx));
        let main = card("desktop-menu-row", &self.entries, self.hover, (menu_w(), most), &self.scroll, p, &palette, behind.as_ref(), cx, on_pick, on_hover);

        // The flyout follows its own (quicker) spring.
        let reduce = mandara_core::spring::motion_profile().reduce;
        self.sub_open.set_instant(reduce);
        self.sub_open.set_target(if self.sub && !self.sheet.closing() { 1.0 } else { 0.0 });
        let moving = self.sub_open.step(self.sub_clock.tick(std::time::Instant::now()));
        if moving {
            window.request_animation_frame();
        } else {
            self.sub_clock.idle();
        }
        let q = self.sub_open.value().clamp(0.0, 1.0);
        if q == 0.0 {
            self.sub_scroll.set_offset(Default::default());
        }
        let sub = (q > 0.0).then(|| {
            let rows = add_entries(cx);
            let sh = height(&rows).min(most);
            let row_y = y + self.add_row().map_or(0.0, |i| row_top(&self.entries, i)) + f32::from(self.scroll.offset().y);
            let (sx, sy) = place_sub(x, row_y, (sub_w(), sh), screen, rtl);
            let toward = if sx < x { 1.0 } else { -1.0 };
            let pick: OnRow<Self> = Rc::new(|this, i, window, cx| this.pick_sub(i, window, cx));
            let hover: OnHover<Self> = Rc::new(|this, i, cx| {
                if this.sub_hover != Some(i) {
                    this.sub_hover = Some(i);
                    cx.notify();
                }
            });
            card("desktop-menu-sub", &rows, self.sub_hover, (sub_w(), most), &self.sub_scroll, q, &palette, behind.as_ref(), cx, pick, hover)
                .id("desktop-menu-sub")
                .occlude()
                .absolute()
                .left(px(sx + (1.0 - q) * OPEN_SLIDE * toward))
                .top(px(sy))
                .opacity(q * p.clamp(0.0, 1.0))
        });

        div()
            .id("desktop-menu-root")
            .size_full()
            .relative()
            .track_focus(&self.focus)
            .font_family(f.ui.clone())
            .text_color(palette.on_surface.hsla())
            .on_key_down(cx.listener(|this, e: &KeyDownEvent, window, cx| this.key(e, window, cx)))
            // Outside clicks close; a right-click moves the menu there.
            .child(
                div()
                    .id("desktop-menu-outside")
                    .absolute()
                    .inset_0()
                    .on_mouse_down(MouseButton::Right, cx.listener(|this, e: &MouseDownEvent, _, cx| {
                        let at = (f32::from(e.position.x), f32::from(e.position.y));
                        // In a split bar's gaps (`bar.right_click_gaps`) the
                        // bar's main menu takes over from this one.
                        if crate::bar::gaps::hit(&this.output, at, Some(this.size), cx).is_some() {
                            let (output, size) = (this.output.clone(), this.size);
                            cx.defer(move |cx| {
                                close(cx);
                                let _ = crate::bar::gaps::route(output, at, Some(size), cx);
                            });
                            return;
                        }
                        this.at = at;
                        this.sub = false;
                        this.hover = None;
                        cx.notify();
                    }))
                    .on_mouse_down(MouseButton::Left, cx.listener(|this, _: &MouseDownEvent, _, cx| {
                        this.sheet.close();
                        cx.notify();
                    }))
                    .on_mouse_down(MouseButton::Middle, cx.listener(|this, _: &MouseDownEvent, _, cx| {
                        this.sheet.close();
                        cx.notify();
                    })),
            )
            .child(main.id("desktop-menu-card").occlude().absolute().left(px(x)).top(px(y + slide)).opacity(p.clamp(0.0, 1.0)))
            .children(sub)
            .read_on(behind.as_ref())
    }
}

/// The open menu's surface: the ring or the classic list.
#[derive(Copy, Clone)]
enum Shown {
    Classic(WindowHandle<DesktopMenu>),
    Ring(WindowHandle<ring::RingMenu>),
}

#[derive(Default)]
struct Open(Option<Shown>);
impl Global for Open {}

/// Closes the desktop menu if it is open.
pub fn close(cx: &mut App) {
    if let Some(shown) = cx.try_global::<Open>().and_then(|m| m.0) {
        match shown {
            Shown::Classic(h) => drop(h.update(cx, |_, window, _| window.remove_window())),
            Shown::Ring(h) => drop(h.update(cx, |_, window, _| window.remove_window())),
        }
        cx.set_global(Open(None));
    }
}

/// Opens the desktop menu at `at` (logical px) on `output`.
pub fn open(output: &str, at: (f32, f32), cx: &mut App) {
    open_with(output, at, None, false, cx);
}

/// [`open`] with the output's logical size when the caller knows it (the
/// wallpaper canvas does). The startup output list misses a display
/// connected later, and a menu surface sized for another output is
/// centred on this one: the card then opened away from the pointer.
pub fn open_sized(output: &str, at: (f32, f32), known: Option<(f32, f32)>, cx: &mut App) {
    open_with(output, at, known, false, cx);
}

/// [`open_sized`] for a right *press* on the desktop whose button is still
/// held: the ring follows the drag ([`drag_moved`]) and letting go on an
/// item picks it ([`drag_released`]).
pub fn open_pressed(output: &str, at: (f32, f32), known: Option<(f32, f32)>, cx: &mut App) {
    open_with(output, at, known, true, cx);
}

fn open_with(output: &str, at: (f32, f32), known: Option<(f32, f32)>, held: bool, cx: &mut App) {
    close(cx);
    if crate::desktop_edit::active(cx) || crate::lock::is_locked() {
        return;
    }
    let cfg = config(cx).read(cx).snapshot();
    let entries = desktop_entries(&cfg, output);
    let size = menu_surface_size(known, || crate::plugins::dock::output_size(output, cx));
    let display = crate::plugins::dock::display_for(output, cx);
    // Over the whole output (zones ignored, so the click point maps 1:1),
    // keyboard for the arrows and Esc.
    let options = crate::plugins::dock::layer_options(SurfaceRole::DesktopMenu, Layer::Overlay, Anchor::TOP | Anchor::BOTTOM | Anchor::LEFT | Anchor::RIGHT, size, Some(IGNORE_ZONES), KeyboardInteractivity::Exclusive, display);
    let output = output.to_string();
    let shown = if cfg.desktop.menu.style == MenuStyle::Ring {
        let menu = cfg.desktop.menu.clone();
        let motion = cfg.motion.surfaces.panels;
        cx.open_window(options, move |window, cx| cx.new(|cx| ring::RingMenu::new(ring::Opening { output, at, size, entries, menu, follow_speed: motion, held }, window, cx))).map(Shown::Ring)
    } else {
        cx.open_window(options, move |window, cx| {
            cx.new(|cx| {
                let focus = cx.focus_handle();
                focus.focus(window, cx);
                DesktopMenu { output, at, size, entries, hover: None, sub: false, sub_hover: None, sub_open: SpringValue::new(0.0, SUB_SPRING), sub_clock: FrameClock::new(), scroll: ScrollHandle::new(), sub_scroll: ScrollHandle::new(), focus, sheet: Sheet::new(OPEN_SPRING) }
            })
        })
        .map(Shown::Classic)
    };
    match shown {
        Ok(h) => cx.set_global(Open(Some(h))),
        Err(err) => tracing::warn!("desktop menu: {err:#}"),
    }
}

/// The right button, still held since it opened the ring, moved to `at`
/// on `output` (the wallpaper canvas reports it).
pub fn drag_moved(output: &str, at: (f32, f32), cx: &mut App) {
    if let Some(Shown::Ring(h)) = cx.try_global::<Open>().and_then(|m| m.0) {
        let _ = h.update(cx, |menu, window, cx| menu.drag_to(output, at, false, window, cx));
    }
}

/// That button was let go at `at`.
pub fn drag_released(output: &str, at: (f32, f32), cx: &mut App) {
    if let Some(Shown::Ring(h)) = cx.try_global::<Open>().and_then(|m| m.0) {
        let _ = h.update(cx, |menu, window, cx| menu.drag_to(output, at, true, window, cx));
    }
}

/// Forgets a menu whose surface removed itself (after its outro).
pub(crate) fn closed(handle: gpui::AnyWindowHandle, cx: &mut App) {
    let ours = cx.try_global::<Open>().and_then(|m| m.0).is_some_and(|s| match s {
        Shown::Classic(h) => h.window_id() == handle.window_id(),
        Shown::Ring(h) => h.window_id() == handle.window_id(),
    });
    if ours {
        cx.set_global(Open(None));
    }
}

/// Layer-shell exclusive zone `-1`: the whole output, whatever the bar
/// reserves.
pub const IGNORE_ZONES: f32 = -1.0;

/// Smallest side, logical px, accepted as an output size for the menu
/// surface: a layer surface asked for a 0 side is a protocol error.
const MIN_SURFACE_SIDE: f32 = 1.0;

/// The menu surface's size: the size the canvas reported for the clicked
/// output when it is usable, else `fallback` (the startup output list).
fn menu_surface_size(known: Option<(f32, f32)>, fallback: impl FnOnce() -> (f32, f32)) -> (f32, f32) {
    let usable = |(w, h): (f32, f32)| w.is_finite() && h.is_finite() && w >= MIN_SURFACE_SIDE && h >= MIN_SURFACE_SIDE;
    match known.filter(|s| usable(*s)) {
        Some(size) => size,
        None => {
            let (w, h) = fallback();
            (w.max(MIN_SURFACE_SIDE), h.max(MIN_SURFACE_SIDE))
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn actions(e: &[Entry]) -> Vec<Action> {
        e.iter().map(|e| e.action.clone()).collect()
    }

    #[test]
    fn the_menu_groups_its_rows_and_offers_next_only_with_a_slideshow() {
        let mut cfg = ShellConfig::default();
        let a = actions(&desktop_entries(&cfg, "DP-1"));
        assert_eq!(a[..2], [Action::EditDesktop, Action::AddMenu]);
        assert!(!a.contains(&Action::NextWallpaper));
        assert!(!a.contains(&Action::ToggleWidgets), "nothing to hide");
        assert_eq!(a.last(), Some(&Action::Studio));
        cfg.wallpaper.slideshow.enabled = true;
        cfg.desktop.widgets.add(mandara_config::desktop_widgets::DesktopWidget::default());
        let e = desktop_entries(&cfg, "DP-1");
        assert!(actions(&e).contains(&Action::NextWallpaper));
        assert!(actions(&e).contains(&Action::ToggleWidgets));
        // Groups are contiguous: one hairline per change.
        let changes = e.windows(2).filter(|w| w[0].group != w[1].group).count();
        assert_eq!(changes, 4);
        assert!(height(&e) > e.len() as f32 * row_h());
    }

    /// Every built-in "Add widget" kind (all plugins on). Third-party or
    /// development plugins installed on the machine are not built-ins: they
    /// belong to `More` by design and must not change this test.
    fn builtin_rows() -> Vec<(AddCategory, Entry)> {
        let mut r = mandara_plugins::PluginRegistry::default();
        crate::plugins::register_builtin(&mut r);
        add_rows(
            r.desktop_widgets().iter().filter(|t| r.get(&t.plugin).is_none_or(|f| f.manifest.origin == mandara_plugins::PluginOrigin::Builtin)),
            |t| t.name.clone(),
        )
    }

    fn distinct(entries: &[&Entry]) -> bool {
        let mut icons: Vec<&str> = entries.iter().map(|e| e.icon).collect();
        icons.sort_unstable();
        let n = icons.len();
        icons.dedup();
        icons.len() == n
    }

    #[test]
    fn add_widget_sorts_its_kinds_into_shelves_with_icons_of_their_own() {
        let rows = builtin_rows();
        assert!(rows.len() > FLAT_ADD_MAX, "enough kinds to need shelves ({})", rows.len());
        assert!(rows.windows(2).all(|w| w[0].0 <= w[1].0), "in shelf order");
        assert!(rows.iter().all(|(c, _)| *c != AddCategory::More), "every built-in kind has its shelf");
        // No two built-in kinds share an icon (the list and any ring).
        assert!(distinct(&rows.iter().map(|(_, e)| e).collect::<Vec<_>>()), "{:?}", rows.iter().map(|(_, e)| e.icon).collect::<Vec<_>>());
        let levels = add_levels(rows.clone());
        assert!(levels.len() <= 12, "{} shelves", levels.len());
        assert!(distinct(&levels.iter().map(|(e, _)| e).collect::<Vec<_>>()), "the shelves' ring reuses an icon");
        let mut seen = 0;
        for (pearl, kids) in &levels {
            assert!(kids.len() <= 12, "{}: {} widgets", pearl.label, kids.len());
            assert!(kids.len() != 1, "a shelf of one is the widget itself");
            assert!(distinct(&kids.iter().collect::<Vec<_>>()), "{} reuses an icon", pearl.label);
            if kids.is_empty() {
                assert!(matches!(pearl.action, Action::Add(_)));
                seen += 1;
            } else {
                assert!(matches!(pearl.action, Action::AddShelf(_)) && pearl.submenu);
                seen += kids.len();
            }
        }
        assert_eq!(seen, rows.len(), "every kind on exactly one ring");
        // A few kinds stay on one ring.
        let few: Vec<_> = rows.into_iter().take(FLAT_ADD_MAX).collect();
        let flat = add_levels(few);
        assert_eq!(flat.len(), FLAT_ADD_MAX);
        assert!(flat.iter().all(|(e, kids)| kids.is_empty() && matches!(e.action, Action::Add(_))));
        // The lists keep every kind, a hairline between shelves.
        let shelves = AddCategory::ALL.iter().map(|c| c.icon()).collect::<Vec<_>>();
        let mut unique = shelves.clone();
        unique.sort_unstable();
        unique.dedup();
        assert_eq!(unique.len(), shelves.len(), "each shelf its own icon");
        assert!(shelves.iter().all(|i| crate::icons::ICON_NAMES.contains(i)));
        assert_eq!(AddCategory::of("someone-elses-plugin"), AddCategory::More);
    }

    #[test]
    fn keybind_hints_come_from_the_compositor_binds() {
        let cfg = ShellConfig::default();
        // The default binds have Super+Shift+S for `screenshot region`.
        let e = desktop_entries(&cfg, "");
        let shot = e.iter().find(|e| e.action == Action::Screenshot).unwrap();
        assert!(matches!(&shot.hint, Some(Hint::Keys(k)) if k.last().map(|s| s.as_ref()) == Some("S")), "{:?}", shot.hint);
    }

    #[test]
    fn the_menu_surface_takes_the_clicked_outputs_size() {
        let startup_first = || (1707.0, 960.0);
        // A display connected after startup: the canvas's size wins.
        assert_eq!(menu_surface_size(Some((1920.0, 1080.0)), startup_first), (1920.0, 1080.0));
        // Unknown or unusable sizes fall back, never to a 0 side.
        assert_eq!(menu_surface_size(None, startup_first), (1707.0, 960.0));
        assert_eq!(menu_surface_size(Some((0.0, 1080.0)), startup_first), (1707.0, 960.0));
        assert_eq!(menu_surface_size(Some((f32::NAN, 1080.0)), startup_first), (1707.0, 960.0));
        assert_eq!(menu_surface_size(None, || (0.0, 0.0)), (MIN_SURFACE_SIDE, MIN_SURFACE_SIDE));
    }

    /// However many rows, a menu ends above the display's edge.
    #[test]
    fn a_menu_never_leaves_the_display() {
        let long = 2000.0_f32;
        for h in [480.0, 720.0, 1080.0] {
            let most = long.min(room(h));
            let ((_, y), _) = place((300.0, h - 20.0), (200.0, most), (1280.0, h), false, false);
            assert!(y >= EDGE && y + most <= h - EDGE, "{h}: {y} + {most}");
        }
    }

    #[test]
    fn the_card_stays_on_screen_and_mirrors() {
        let screen = (1000.0, 800.0);
        let ((x, y), down) = place((100.0, 100.0), (200.0, 300.0), screen, false, false);
        assert!(down && x > 100.0 && y > 100.0);
        // Near the right / bottom edges it flips to the other side.
        let ((x, y), down) = place((950.0, 700.0), (200.0, 300.0), screen, false, false);
        assert!(!down && x + 200.0 <= 950.0 && y + 300.0 <= 700.0);
        // Right to left: it opens to the left of the pointer.
        let ((x, _), _) = place((500.0, 100.0), (200.0, 300.0), screen, true, false);
        assert!(x + 200.0 <= 500.0);
        let (sx, _) = place_sub(700.0, 100.0, (sub_w(), 200.0), screen, false);
        assert!(sx + sub_w() <= 700.0, "no room on the right: the flyout goes left");
    }
}
