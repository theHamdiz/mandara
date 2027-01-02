//! The `config.toml` schema. Every section is `#[serde(default)]` so partial
//! or older config files keep loading.

use std::collections::BTreeMap;
use std::path::PathBuf;

use mandara_theme::{PaletteAdjustments, ThemeSource};
use serde::{Deserialize, Serialize};

pub use crate::motion::MotionConfig;
use crate::surfaces;

/// °F per °C and °F at 0 °C.
const FAHRENHEIT_PER_CELSIUS: f32 = 9.0 / 5.0;
const FAHRENHEIT_AT_ZERO_CELSIUS: f32 = 32.0;
/// Kilometres in a statute mile.
const KM_PER_MILE: f32 = 1.609_344;

/// Default values of the config schema, in one place.
pub mod defaults {
    /// Pointer dwell on a screen edge before its overlay opens, ms.
    pub const EDGE_DWELL_MS: u64 = 140;
    /// Left sidebar width, logical px.
    pub const SIDEBAR_WIDTH_PX: f32 = 392.0;
    /// Palette cross-fade when the theme changes, ms (CLAUDE.md: 450 ms).
    pub const THEME_TRANSITION_MS: u64 = 450;
    /// Light / dark travels between the shell and the desktop.
    pub const THEME_SYNC_SYSTEM: bool = true;
    /// The palette is written for apps that draw their own controls.
    pub const THEME_DESKTOP_COLORS: bool = true;
    /// Bar geometry, logical px: height (slim, ~30 px), gaps to the screen
    /// edge and sides, pill corner radius, the flare joining a panel to the
    /// bar, and panel corner radius.
    pub const BAR_HEIGHT_PX: f32 = 30.0;
    pub const BAR_EDGE_GAP_PX: f32 = 6.0;
    pub const BAR_SIDE_GAP_PX: f32 = 8.0;
    pub const BAR_CORNER_RADIUS_PX: f32 = 15.0;
    pub const BAR_FLARE_RADIUS_PX: f32 = 18.0;
    pub const PANEL_RADIUS_PX: f32 = 26.0;
    /// Width of the polkit and keyring password dialogs, logical px.
    pub const AUTH_DIALOG_WIDTH_PX: f32 = 440.0;
    /// Bounds of [`AUTH_DIALOG_WIDTH_PX`].
    pub const AUTH_DIALOG_WIDTH_RANGE: (f32, f32) = (360.0, 640.0);
    /// Spring physics (CLAUDE.md defaults).
    pub const SPRING_STIFFNESS: f32 = 280.0;
    pub const SPRING_DAMPING: f32 = 24.0;
    pub const SPRING_MASS: f32 = 1.0;
    /// Playback speed of the shipped spring: settles within 2 % in about
    /// 0.3 s with the same shape (earlier releases played it at 1.0).
    pub const SPRING_SPEED: f32 = 1.2;
    /// Wallpaper picker: magnification of the focused thumbnail.
    pub const WALLPAPER_PICKER_FOCUS: f32 = 2.6;
    /// Desktop clock position as fractions of the screen.
    pub const DESKTOP_CLOCK_X: f32 = 0.5;
    pub const DESKTOP_CLOCK_Y: f32 = 0.32;
    /// Wallpaper cross-fade, ms.
    pub const WALLPAPER_CROSSFADE_MS: u64 = 700;
    /// Model depth mode, manual split: where the clock sits in the scene's
    /// depth (0 = far background, 1 = nearest), and its bounds (the ends
    /// would put everything or nothing in front).
    pub const DEPTH_SPLIT: f32 = 0.5;
    pub const DEPTH_SPLIT_RANGE: (f32, f32) = (0.05, 0.95);
    /// Launcher results shown.
    pub const LAUNCHER_MAX_RESULTS: usize = 7;
    /// Regular body text weight (CSS scale).
    pub const FONT_WEIGHT_REGULAR: u16 = 400;
}

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct ShellConfig {
    pub general: GeneralConfig,
    pub appearance: AppearanceConfig,
    pub theme: ThemeConfig,
    /// Every bar (`crate::bars`): keyed by id, ordered, first is primary.
    pub bars: crate::bars::BarsConfig,
    /// The single `[bar]` table of older configs. Read once by
    /// [`ShellConfig::migrate_legacy`] and never written again.
    #[serde(rename = "bar", default, skip_serializing)]
    pub legacy_bar: Option<BarConfig>,
    pub motion: MotionConfig,
    pub typography: TypographyConfig,
    /// The Typography plugin's font library.
    pub font_library: FontLibraryConfig,
    pub wallpaper: WallpaperConfig,
    pub launcher: LauncherConfig,
    /// Grain over Studio, cards, bars, the launcher and panels (each off
    /// until a style is picked).
    #[serde(default = "crate::grain::absent_surfaces")]
    pub grain: crate::grain::SurfaceGrain,
    /// The app dock (`crate::workflow`).
    #[serde(default = "crate::dock::absent_table")]
    pub dock: crate::workflow::DockConfig,
    /// The Alt-Tab window switcher.
    pub switcher: crate::workflow::SwitcherConfig,
    /// Screen time / digital wellbeing.
    pub screen_time: crate::workflow::ScreenTimeConfig,
    /// Clipboard history.
    pub clipboard: crate::workflow::ClipboardConfig,
    pub integrations: IntegrationsConfig,
    pub plugins: PluginsConfig,
    pub sidebar: SidebarConfig,
    /// The left and right side bars of plugin chips (`crate::side_bars`).
    pub side_bars: crate::side_bars::SideBarsConfig,
    /// Drop-down panels opened from the bar (`crate::surfaces`).
    pub panels: crate::surfaces::PanelsConfig,
    pub edges: EdgeTriggers,
    /// The bar's customizable right-click menu (`[bar_menu]`).
    #[serde(default)]
    pub bar_menu: crate::bar_menu::BarMenuConfig,
    /// What the main menu's pages hold (`[main_menu]`).
    #[serde(default)]
    pub main_menu: crate::main_menu::MainMenuConfig,
    /// Buttons of your own (`[bar_buttons.<id>]`). Also kept while there are
    /// none, so that `mandara msg config set` finds it.
    #[serde(default)]
    pub bar_buttons: crate::bar_buttons::BarButtons,
    pub compositor: crate::compositor::CompositorConfig,
    /// Screen colour temperature (`crate::outputs`).
    pub night_light: crate::outputs::NightLightConfig,
    /// Display profiles, surface placement per output, external brightness.
    pub displays: crate::outputs::DisplaysConfig,
    /// Idle stages and lock behaviour (`crate::power`).
    pub idle: crate::power::IdleConfig,
    /// Battery alerts and automatic power profiles.
    pub power: crate::power::PowerConfig,
    /// The power / session menu.
    pub session_menu: crate::power::SessionMenuConfig,
    /// Commands run on shell events.
    pub hooks: crate::power::HooksConfig,
    /// Clock / date formats (`crate::desktop`).
    pub datetime: crate::desktop::DateTimeConfig,
    /// ICS calendar subscriptions and reminders.
    pub calendar: crate::desktop::CalendarConfig,
    /// The location shared by weather, prayer times and schedules.
    pub location: crate::desktop::LocationConfig,
    pub weather: crate::desktop::WeatherConfig,
    /// The lock screen's look.
    pub lock: crate::desktop::LockConfig,
    pub hot_corners: crate::desktop::HotCornersConfig,
    pub screen_corners: crate::desktop::ScreenCornersConfig,
    /// Interface style: radii, shadows, borders.
    pub style: crate::desktop::StyleConfig,
    /// A selected Studio Look; absent means the existing shell-following style.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub studio: Option<Box<crate::studio::StudioAppearance>>,
    /// Notification popups, history, rules and quiet modes (`crate::alerts`).
    pub notifications: crate::alerts::NotificationsConfig,
    /// On-screen display kinds and look.
    pub osd: crate::alerts::OsdConfig,
    /// Volume step, over-amplification, device names, per-app outputs.
    pub audio: crate::alerts::AudioConfig,
    /// Media player preferences.
    pub media: crate::alerts::MediaConfig,
    /// Shell event sounds.
    pub sounds: crate::alerts::SoundsConfig,
    /// Microphone / camera / screen-share indicators.
    pub privacy: crate::alerts::PrivacyConfig,
    /// Preferred terminal / file manager / browser (`crate::apps`).
    pub apps: crate::apps::AppsConfig,
    /// VPN and hotspot preferences (`crate::connectivity`).
    pub network: crate::connectivity::NetworkConfig,
    /// Pairing agent, auto-connect, adapter.
    pub bluetooth: crate::connectivity::BluetoothConfig,
    /// Mandara's own updates and marketplace plugin updates.
    pub updates: UpdatesConfig,
    /// Pacing of the GPU audio visualizer cards (`crate::desktop_cards`).
    pub visualizers: crate::desktop_cards::VisualizersConfig,
    /// The one-click looks gallery (`crate::looks`).
    pub looks: crate::looks::LooksState,
    /// Widgets painted on the wallpaper layer (`crate::desktop_widgets`).
    pub desktop: crate::desktop_widgets::DesktopConfig,
}

/// The weather plugin's id: placed in a bar or the sidebar, it shows the
/// forecast ([`ShellConfig::shows_weather`]).
pub const WEATHER_PLUGIN: &str = "weather";

/// What keeps `bar`, at the bottom edge, from having the dock between its
/// pills.
/// `joined`: side bars make it one frame with them; `crowded`: another bar
/// stands on it.
fn bar_inline_blocker(bar: &BarConfig, joined: bool, crowded: bool) -> Option<DockInlineBlocker> {
    if bar.layout != BarLayout::FloatingPills {
        Some(DockInlineBlocker::NoBottomFloatingPillsBar)
    } else if joined {
        Some(DockInlineBlocker::BarJoined)
    } else if crowded {
        Some(DockInlineBlocker::AnotherBottomBar)
    } else if bar.auto_hide.mode != crate::desktop::AutoHideMode::Never {
        Some(DockInlineBlocker::BarAutoHides)
    } else if bar.center.iter().any(|id| !id.trim().is_empty()) {
        Some(DockInlineBlocker::CenterNotEmpty)
    } else {
        None
    }
}

/// Reason [`ShellConfig::dock_inline_blocker`] prevents the dock from sharing
/// the bottom bar's edge.
#[derive(Copy, Clone, Debug, PartialEq, Eq)]
pub enum DockInlineBlocker {
    /// The dock is placed on the left or right edge instead of the bottom.
    DockNotBottom,
    /// There is no enabled `FloatingPills` bar on the bottom edge.
    NoBottomFloatingPillsBar,
    /// The side bars join the bottom bar, which draws it as one long frame.
    BarJoined,
    /// Another bar stands on the bottom one, where the dock would reach.
    AnotherBottomBar,
    /// The bottom bar hides automatically, so there is no fixed row to share.
    BarAutoHides,
    /// The bottom bar's center zone still holds items.
    CenterNotEmpty,
}

impl ShellConfig {
    /// `true` when the sidebar sits on the right edge (and the session dock
    /// therefore on the left).
    pub fn sidebar_on_right(&self) -> bool {
        match self.sidebar.side {
            SidebarSide::Left => false,
            SidebarSide::Right => true,
            SidebarSide::Auto => self.general.locale.is_rtl(),
        }
    }

    /// The dock's settings as drawn: sanitized, and moved to the bottom
    /// edge while a side bar holds its edge (the two can't share one).
    pub fn dock_sanitized(&self) -> crate::dock::DockConfig {
        let mut d = self.dock.sanitized();
        d.position = self.dock_position();
        self.material_dock(&mut d);
        d
    }

    /// The edge the dock is drawn at ([`Self::dock_sanitized`]).
    pub fn dock_position(&self) -> crate::dock::DockPosition {
        use crate::dock::DockPosition;
        // Any bar or side bar holds a left / right edge (the two can't share
        // one).
        let bar_takes = |edge: BarPosition| {
            self.bars
                .in_order()
                .any(|(_, bar)| bar.enabled && bar.position == edge)
        };
        let taken = match self.dock.position {
            DockPosition::Left => bar_takes(BarPosition::Left) || self.side_bar_on(false),
            DockPosition::Right => bar_takes(BarPosition::Right) || self.side_bar_on(true),
            _ => false,
        };
        if taken { DockPosition::Bottom } else { self.dock.position }
    }

    /// The bar that reaches the bottom edge on `output`, as the bars stack
    /// there: the primary one where it sits at the bottom, else the first
    /// other bottom bar. The dock can share the edge with this bar alone.
    pub fn bottom_edge_bar<'a>(&'a self, output: &'a str) -> Option<(&'a str, &'a BarConfig)> {
        let primary = self.bars.primary_id();
        let mut first = None;
        for (id, bar) in self.bars_on_output(output) {
            if bar.position != BarPosition::Bottom {
                continue;
            }
            if primary == Some(id) {
                return Some((id, bar));
            }
            first = first.or(Some((id, bar)));
        }
        first
    }

    /// Why the dock cannot share the bottom bar's edge right now, if anything
    /// blocks it: on `monitor`, or with `None` on every display (nothing
    /// blocks it once one display's bottom bar has room for it).
    pub fn dock_inline_blocker<'a>(&'a self, monitor: Option<&'a str>) -> Option<DockInlineBlocker> {
        use crate::dock::DockPosition;

        if self.dock_position() != DockPosition::Bottom {
            return Some(DockInlineBlocker::DockNotBottom);
        }
        if let Some(name) = monitor {
            return match self.bottom_edge_bar(name) {
                Some((id, bar)) => {
                    let joined = self.bars.primary_id() == Some(id) && self.side_bars_join_on(name);
                    let crowded = self.bars_on_output(name).any(|(other, bar)| other != id && bar.position == BarPosition::Bottom);
                    bar_inline_blocker(bar, joined, crowded)
                }
                None => Some(DockInlineBlocker::NoBottomFloatingPillsBar),
            };
        }
        // Every display a setting names, and one that none does.
        const UNNAMED: &str = "\0";
        let named = |set: &'a crate::outputs::ScreenSet| set.outputs.iter().map(String::as_str);
        let bars = self.bars.in_order().flat_map(|(_, bar)| named(&bar.displays).chain(bar.monitors.split(',')));
        let outputs = bars.chain(named(&self.displays.surfaces.bar)).chain(self.displays.primary.as_deref());
        let mut first = None;
        for name in outputs.map(str::trim).filter(|name| !name.is_empty()).chain([UNNAMED]) {
            // (`?`: this display's bar has room, so nothing blocks it.)
            let blocker = self.dock_inline_blocker(Some(name))?;
            // What a bar there says is more use than that there is none.
            if first.is_none() || first == Some(DockInlineBlocker::NoBottomFloatingPillsBar) {
                first = Some(blocker);
            }
        }
        Some(first.unwrap_or(DockInlineBlocker::NoBottomFloatingPillsBar))
    }

    /// Whether the dock is allowed to sit inline between the bottom bar's pills
    /// on `monitor`.
    pub fn dock_can_share_bar_edge(&self, monitor: Option<&str>) -> bool {
        self.dock.share_bar_edge && self.dock_inline_blocker(monitor).is_none()
    }

    /// The compositor settings as emitted: `look.gaps_follow_bar` resolved
    /// to the bar's side gap, so windows keep the same spacing from the
    /// screen edges and each other as the bar keeps from the screen.
    ///
    /// Mandara's hot corners also switch the compositor's own hot corner
    /// off while any corner is active (see
    /// [`crate::desktop::HotCornersConfig::any_active`]).
    pub fn effective_compositor(
        &self,
    ) -> std::borrow::Cow<'_, crate::compositor::CompositorConfig> {
        let hot_corners = self.hot_corners.any_active();
        // Cursor themes are a plugin: switched off, Mandara leaves the
        // cursor configuration entirely to the compositor and the user.
        let cursor_off = !self.cursors_enabled()
            && self.compositor.input.cursor != crate::input::CursorInput::default();
        if !self.compositor.look.gaps_follow_bar && !hot_corners && !cursor_off {
            return std::borrow::Cow::Borrowed(&self.compositor);
        }
        let mut c = self.compositor.clone();
        if cursor_off {
            c.input.cursor = crate::input::CursorInput::default();
        }
        if let Some(gap) = self.followed_gap() {
            c.look.gaps_outer = Some(gap);
            c.look.gaps_inner = Some(gap);
        }
        c.disable_builtin_hot_corners |= hot_corners;
        std::borrow::Cow::Owned(c)
    }

    /// The window gap the primary bar's side spacing sets while
    /// Compositor → Gaps follow the bar is on (`None` while it is off).
    pub fn followed_gap(&self) -> Option<u32> {
        self.compositor
            .look
            .gaps_follow_bar
            .then(|| self.bar().side_gap.max(0.0).round() as u32)
    }

    /// Whether the weather is shown somewhere (the weather plugin in a bar,
    /// a side bar or the sidebar, the depth clock's date line with weather, or a
    /// desktop widget that shows it): with weather on, that starts the
    /// forecast requests for your location.
    pub fn shows_weather(&self) -> bool {
        let placed = |list: &[String]| list.iter().any(|p| p == WEATHER_PLUGIN);
        self.bars.in_order().any(|(_, bar)| bar.shows_item(WEATHER_PLUGIN))
            || [false, true].into_iter().any(|right| self.side_bar_shows_somewhere(right) && self.side_bars.side(right).shows_item(WEATHER_PLUGIN))
            || self.sidebar.tabs.iter().any(|tab| placed(&tab.cards))
            || (self.wallpaper.desktop_clock && self.wallpaper.show_date && self.wallpaper.show_weather)
            || self.desktop.widgets.painted().any(|w| w.kind.uses_weather())
    }

    /// Whether the opt-in cursor themes plugin is on (its cursor settings
    /// are emitted and applied only then).
    pub fn cursors_enabled(&self) -> bool {
        self.plugins.opted_in(crate::upgrade::CURSORS_ID)
    }

    /// Whether the opt-in icon themes plugin is on (only then does Mandara
    /// install themes from the gallery or set the desktop's icon theme).
    pub fn icons_enabled(&self) -> bool {
        self.plugins.opted_in(crate::upgrade::ICONS_ID)
    }

    /// Whether the opt-in sound themes plugin is on (only then does
    /// Mandara install sound themes or set the desktop's sound theme).
    pub fn sound_themes_enabled(&self) -> bool {
        self.plugins.opted_in(crate::upgrade::SOUND_THEMES_ID)
    }

    /// Whether the opt-in Wallhaven plugin is on (online wallpapers in the
    /// picker; no Wallhaven request is made otherwise).
    pub fn wallhaven_enabled(&self) -> bool {
        self.plugins.opted_in(crate::upgrade::WALLHAVEN_ID)
    }

    /// The layout list behind `lane`.
    pub fn layout_lane(&self, lane: LayoutLane) -> &Vec<String> {
        match lane {
            LayoutLane::BarLeft => &self.bar().left,
            LayoutLane::BarCenter => &self.bar().center,
            LayoutLane::BarRight => &self.bar().right,
            LayoutLane::Sidebar => self.sidebar.tabs.first().map_or(&NO_CARDS, |t| &t.cards),
        }
    }

    pub fn layout_lane_mut(&mut self, lane: LayoutLane) -> &mut Vec<String> {
        match lane {
            LayoutLane::BarLeft => &mut self.bar_mut().left,
            LayoutLane::BarCenter => &mut self.bar_mut().center,
            LayoutLane::BarRight => &mut self.bar_mut().right,
            LayoutLane::Sidebar => {
                if self.sidebar.tabs.is_empty() {
                    self.sidebar.normalize_tabs();
                }
                &mut self.sidebar.tabs[0].cards
            }
        }
    }

    /// The list a slot points into (a sidebar slot names its tab; a tab
    /// that no longer exists falls back to the last one). A bar slot names
    /// its bar; a bar that no longer exists falls back to the primary.
    fn slot_list_mut(&mut self, slot: &LayoutSlot) -> &mut Vec<String> {
        if slot.lane != LayoutLane::Sidebar {
            let bar = if slot.bar.is_empty() || !self.bars.bars.contains_key(&slot.bar) {
                self.bar_mut()
            } else {
                let id = slot.bar.clone();
                self.bars
                    .bars
                    .get_mut(&id)
                    .unwrap_or_else(|| unreachable!("checked above"))
            };
            return match slot.lane {
                LayoutLane::BarLeft => &mut bar.left,
                LayoutLane::BarCenter => &mut bar.center,
                LayoutLane::BarRight => &mut bar.right,
                LayoutLane::Sidebar => unreachable!("checked above"),
            };
        }
        if self.sidebar.tabs.is_empty() {
            self.sidebar.normalize_tabs();
        }
        let tab = slot.tab.min(self.sidebar.tabs.len() - 1);
        &mut self.sidebar.tabs[tab].cards
    }

    /// Every place `id` sits in every bar's layout and the sidebar's tabs
    /// (every sidebar tab that shows it).
    pub fn plugin_places(&self, id: &str) -> Vec<LayoutSlot> {
        let mut places = Vec::new();
        for (bar_id, bar) in self.bars.in_order() {
            for lane in [
                LayoutLane::BarLeft,
                LayoutLane::BarCenter,
                LayoutLane::BarRight,
            ] {
                let list = match lane {
                    LayoutLane::BarLeft => &bar.left,
                    LayoutLane::BarCenter => &bar.center,
                    LayoutLane::BarRight => &bar.right,
                    LayoutLane::Sidebar => continue,
                };
                if let Some(index) = list.iter().position(|p| p == id) {
                    places.push(LayoutSlot {
                        bar: bar_id.to_string(),
                        ..LayoutSlot::new(lane, index)
                    });
                }
            }
        }
        for (tab, t) in self.sidebar.tabs.iter().enumerate() {
            if let Some(index) = t.cards.iter().position(|p| p == id) {
                places.push(LayoutSlot {
                    tab,
                    ..LayoutSlot::new(LayoutLane::Sidebar, index)
                });
            }
        }
        places
    }

    /// Takes `id` out of every layout list (every bar, every sidebar tab),
    /// returning where it was.
    pub fn take_plugin_places(&mut self, id: &str) -> Vec<LayoutSlot> {
        let places = self.plugin_places(id);
        for bar in self.bars.bars.values_mut() {
            bar.left.retain(|p| p != id);
            bar.center.retain(|p| p != id);
            bar.right.retain(|p| p != id);
            bar.hidden_items.retain(|p| p != id);
        }
        for right in [false, true] {
            self.side_bars.side_mut(right).hidden_items.retain(|p| p != id);
        }
        for tab in &mut self.sidebar.tabs {
            tab.cards.retain(|p| p != id);
        }
        places
    }

    /// Puts `id` back at `places` (indices clamped to the list's current
    /// length; lists that already hold it are left alone).
    pub fn put_plugin_places(&mut self, id: &str, places: &[LayoutSlot]) {
        for slot in places {
            let list = self.slot_list_mut(slot);
            if !list.iter().any(|p| p == id) {
                list.insert(slot.index.min(list.len()), id.to_string());
            }
        }
    }

    /// Where `id` sits in the default layout (empty for plugins the
    /// default bar and sidebar don't show).
    pub fn default_plugin_places(id: &str) -> Vec<LayoutSlot> {
        ShellConfig::default().plugin_places(id)
    }

    /// Whether the app dock (the opt-in `dock` plugin) is switched on.
    pub fn dock_enabled(&self) -> bool {
        let id = crate::workflow::DOCK_PLUGIN_ID;
        !self.plugins.disabled.iter().any(|p| p == id)
            && !self.plugins.is_removed(id)
            && self.plugins.enabled.iter().any(|p| p == id)
    }

    /// Whether resting the pointer on the bottom edge opens the launcher.
    /// While the dock is on, that edge belongs to the dock, so the launcher
    /// becomes click-only (the dock's launcher button, the bar, keybinds).
    pub fn launcher_hover_enabled(&self) -> bool {
        self.launcher.enabled && self.edges.launcher_bottom && !self.dock_enabled()
    }

    /// Room a launcher drawer on the bottom edge keeps free for the dock
    /// (its band plus the same gap above it), or `None` when no dock sits on
    /// the bottom edge.
    pub fn dock_bottom_clearance(&self) -> Option<f32> {
        (self.dock_enabled() && self.dock.position == crate::workflow::DockPosition::Bottom)
            .then(|| self.dock.band() + self.dock.margin)
    }

    /// Whether a right-click in the bar's strip, between its pieces, opens
    /// the main menu (`bar.right_click_gaps`). Only a split bar has gaps:
    /// a full-width bar (and a side bar, always the edge frame) has none.
    /// Clicks that pass through empty bar space, or empty bar space that
    /// opens the desktop's menu itself, leave the gaps to the desktop too.
    pub fn bar_gaps_open_menu(&self) -> bool {
        let bar = self.bar();
        bar.right_click_gaps
            && !self.bar_layout().is_full_width()
            && !bar.click_through
            && bar.right_click == crate::surfaces::BarRightClick::MainMenu
    }

    /// Whether the dock shows on `output` (`index` in output order):
    /// `[displays.surfaces.dock]`, or the dock's own `displays` / `monitors`
    /// while the assignment is still at its default.
    pub fn dock_on_output(&self, output: &str, index: usize) -> bool {
        use crate::outputs::{ScreenSet, SurfaceKind, assignment};
        if self.displays.surfaces.dock == ScreenSet::default() {
            return self.dock.shows_on(output, index);
        }
        assignment(&self.displays, SurfaceKind::Dock, output)
    }

    /// Whether the dock's displays are left at every output (none narrowed
    /// down by a main display or a list), so it shows wherever there is an
    /// output, whichever ones are connected.
    pub fn dock_on_every_output(&self) -> bool {
        use crate::outputs::{ScreenChoice, ScreenSet};
        use crate::workflow::DockDisplays;
        let set = &self.displays.surfaces.dock;
        if *set == ScreenSet::default() {
            return self.dock.displays == DockDisplays::All;
        }
        match set.show_on {
            ScreenChoice::All => true,
            ScreenChoice::Primary => self
                .displays
                .primary
                .as_deref()
                .is_none_or(|p| p.trim().is_empty()),
            ScreenChoice::Selected => set.outputs.is_empty(),
        }
    }

    /// Moves settings that predate the current schema into place: the single
    /// `[bar]` table and `[displays.surfaces.bar]` into the primary bar,
    /// per-bar `bar.monitors` into `bar.displays`, and the dock's listed
    /// displays (and its "first display" once a main display is set) into
    /// `[displays.surfaces]`, and bars in Material's older, roomier form into
    /// today's. A setting already chosen keeps it. Returns whether anything
    /// moved.
    pub fn migrate_legacy(&mut self) -> bool {
        use crate::outputs::{ScreenChoice, ScreenSet};
        use crate::workflow::DockDisplays;
        let mut moved = false;
        // The old single `[bar]` table becomes `bars.main`. `[serde(default)]`
        // fills `bars` with the shipped default, so "untouched default" is
        // how a file without a `[bars]` table is recognised.
        if let Some(mut bar) = self.legacy_bar.take() {
            let untouched = self.bars == crate::bars::BarsConfig::default();
            if self.bars.bars.is_empty() || untouched {
                if bar.displays == ScreenSet::default()
                    && self.displays.surfaces.bar != ScreenSet::default()
                {
                    bar.displays = self.displays.surfaces.bar.clone();
                    self.displays.surfaces.bar = ScreenSet::default();
                }
                self.bars.bars.clear();
                self.bars.order.clear();
                self.bars
                    .bars
                    .insert(crate::bars::PRIMARY_ID.to_string(), bar);
                self.bars.order = vec![crate::bars::PRIMARY_ID.to_string()];
            }
            moved = true;
        }
        // A global `[displays.surfaces.bar]` (written by older versions)
        // becomes the primary bar's own display set.
        if self.displays.surfaces.bar != ScreenSet::default() {
            if let Some(primary) = self.bars.primary_mut()
                && primary.displays == ScreenSet::default()
            {
                primary.displays = std::mem::take(&mut self.displays.surfaces.bar);
                moved = true;
            }
            if self.displays.surfaces.bar != ScreenSet::default() {
                self.displays.surfaces.bar = ScreenSet::default();
                moved = true;
            }
        }
        if self.bars.sanitize() {
            moved = true;
        }
        for bar in self.bars.bars.values_mut() {
            moved |= crate::language::BarForm::tighten(bar);
        }
        if self.displays.surfaces.dock == ScreenSet::default() {
            let dock = &mut self.dock;
            let set = match dock.displays {
                DockDisplays::Listed if !dock.monitors.is_empty() => Some(ScreenSet {
                    show_on: ScreenChoice::Selected,
                    outputs: dock.monitors.clone(),
                }),
                // "First display" only maps onto "main display" once one is set.
                DockDisplays::Primary if self.displays.primary.is_some() => Some(ScreenSet {
                    show_on: ScreenChoice::Primary,
                    outputs: Vec::new(),
                }),
                _ => None,
            };
            if let Some(set) = set {
                self.displays.surfaces.dock = set;
                dock.displays = DockDisplays::All;
                dock.monitors.clear();
                moved = true;
            }
        }
        moved
    }

    /// The launch options in effect: the launcher's own terminal, else the
    /// preferred terminal from `[apps]` (a desktop id resolves to its
    /// program and options, and then to the flag that runs a command).
    pub fn launch_options(&self) -> crate::workflow::LaunchOptions {
        let mut options = self.launcher.launch.clone();
        if options.terminal.trim().is_empty()
            && let Some(term) = self.apps.launching_terminal()
        {
            options.terminal = crate::apps::running_a_command(term);
        }
        options
    }

    /// The measurement system in effect. Older configs carried a weather-only
    /// `[plugins.settings.weather] fahrenheit = true`; with the global setting
    /// still at its default that legacy flag is honoured as Imperial.
    pub fn units(&self) -> Units {
        match self.general.units {
            Units::Metric if self.plugins.setting("weather", "fahrenheit", false) => {
                Units::Imperial
            }
            units => units,
        }
    }
}

/// Screen-edge hover triggers.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct EdgeTriggers {
    /// Open the launcher when the pointer rests on the bottom edge.
    pub launcher_bottom: bool,
    /// Open the power/session dock from its edge — the one opposite the
    /// sidebar (MangoWM and Hyprland; Niri scrolls with screen edges).
    pub session_right: bool,
    /// Pointer dwell before an edge triggers, in milliseconds.
    pub dwell_ms: u64,
    /// Hover menus on screen edges (`[[edges.menus]]`).
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub menus: Vec<crate::bar_menu::EdgeMenu>,
}

impl Default for EdgeTriggers {
    fn default() -> Self {
        Self {
            launcher_bottom: true,
            session_right: true,
            dwell_ms: defaults::EDGE_DWELL_MS,
            menus: Vec::new(),
        }
    }
}

/// Which screen edge the sidebar lives on. The session dock always takes
/// the opposite edge.
#[derive(Copy, Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum SidebarSide {
    /// Left for left-to-right locales, right for Arabic (RTL).
    #[default]
    Auto,
    Left,
    Right,
}

/// How the sidebar shares the screen with windows.
#[derive(Copy, Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum SidebarMode {
    /// Floats over windows while open and reserves nothing, so opening it
    /// never makes the compositor re-tile (the smoothest).
    #[default]
    Float,
    /// Pushes windows aside while open and gives the space back on close.
    Push,
    /// Always open, with its width reserved.
    Pinned,
}

impl SidebarMode {
    /// Whether an open sidebar reserves its width as an exclusive zone.
    pub fn reserves_space(self) -> bool {
        matches!(self, Self::Push | Self::Pinned)
    }
}

/// The auto-hiding sidebar drawer.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(default, from = "SidebarConfigFile")]
pub struct SidebarConfig {
    pub enabled: bool,
    pub side: SidebarSide,
    /// Reveal when the pointer touches the sidebar's screen edge.
    pub hover_reveal: bool,
    pub width: f32,
    /// Float over windows, push them aside while open, or stay pinned.
    pub mode: SidebarMode,
    /// The mode the sidebar's pin button returns to when unpinning.
    pub unpinned_mode: SidebarMode,
    /// The tabs of plugin cards, in strip order (see `crate::sidebar`).
    /// Older configs' single `cards = [...]` list reads as the first tab.
    pub tabs: Vec<crate::sidebar::SidebarTab>,
    /// Notifications get their own built-in sidebar tab (after the user's
    /// tabs) instead of a card.
    pub notifications_tab: bool,
    /// Every opening shows the first tab instead of the one used last.
    pub always_first_tab: bool,
    /// The "+" at the end of the tab strip that makes a new tab in place.
    pub add_tab_button: bool,
    /// Shape, spacing and motion (shared by the power dock).
    pub look: crate::surfaces::SidebarLook,
}

impl SidebarConfig {
    /// Kept open with its space reserved.
    pub fn pinned(&self) -> bool {
        self.mode == SidebarMode::Pinned
    }

    /// Pins, or unpins back to the mode it had before pinning.
    pub fn set_pinned(&mut self, pinned: bool) {
        match (pinned, self.pinned()) {
            (true, false) => {
                self.unpinned_mode = self.mode;
                self.mode = SidebarMode::Pinned;
            }
            (false, true) => {
                self.mode = if self.unpinned_mode == SidebarMode::Pinned {
                    SidebarMode::Float
                } else {
                    self.unpinned_mode
                }
            }
            _ => {}
        }
    }
}

/// `[sidebar]` as written on disk: also reads the old `pinned = true`
/// (before the three modes) as [`SidebarMode::Pinned`].
#[derive(Deserialize)]
#[serde(default)]
struct SidebarConfigFile {
    enabled: bool,
    side: SidebarSide,
    hover_reveal: bool,
    width: f32,
    mode: Option<SidebarMode>,
    unpinned_mode: SidebarMode,
    /// Pre-mode configs: `true` meant pinned.
    pinned: Option<bool>,
    /// Pre-tab configs: the one card list (becomes the Overview tab).
    cards: Option<Vec<String>>,
    tabs: Option<Vec<crate::sidebar::SidebarTab>>,
    notifications_tab: bool,
    always_first_tab: bool,
    add_tab_button: bool,
    look: crate::surfaces::SidebarLook,
}

impl Default for SidebarConfigFile {
    fn default() -> Self {
        let d = SidebarConfig::default();
        Self {
            enabled: d.enabled,
            side: d.side,
            hover_reveal: d.hover_reveal,
            width: d.width,
            mode: None,
            unpinned_mode: d.unpinned_mode,
            pinned: None,
            cards: None,
            tabs: None,
            notifications_tab: d.notifications_tab,
            always_first_tab: d.always_first_tab,
            add_tab_button: d.add_tab_button,
            look: d.look,
        }
    }
}

impl From<SidebarConfigFile> for SidebarConfig {
    fn from(f: SidebarConfigFile) -> Self {
        let mode = f.mode.unwrap_or(if f.pinned == Some(true) {
            SidebarMode::Pinned
        } else {
            SidebarMode::Float
        });
        let tabs = match (f.tabs, f.cards) {
            (Some(tabs), _) if !tabs.is_empty() => tabs,
            (_, Some(cards)) => vec![crate::sidebar::SidebarTab::overview(cards)],
            _ => SidebarConfig::default().tabs,
        };
        let mut c = Self {
            enabled: f.enabled,
            side: f.side,
            hover_reveal: f.hover_reveal,
            width: f.width,
            mode,
            unpinned_mode: f.unpinned_mode,
            tabs,
            notifications_tab: f.notifications_tab,
            always_first_tab: f.always_first_tab,
            add_tab_button: f.add_tab_button,
            look: f.look,
        };
        c.normalize_tabs();
        c
    }
}

impl Default for SidebarConfig {
    fn default() -> Self {
        Self {
            enabled: true,
            side: SidebarSide::Auto,
            hover_reveal: true,
            width: defaults::SIDEBAR_WIDTH_PX,
            mode: SidebarMode::Float,
            unpinned_mode: SidebarMode::Float,
            tabs: vec![crate::sidebar::SidebarTab::overview(ids(&[
                "quick-settings",
                "weather",
                "media",
                "audio",
                "resources",
            ]))],
            notifications_tab: true,
            always_first_tab: false,
            add_tab_button: true,
            look: crate::surfaces::SidebarLook::default(),
        }
    }
}

/// How app icons are drawn.
#[derive(Copy, Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum IconStyle {
    /// Monochrome symbolic icons tinted with the palette (theme permitting).
    #[default]
    Monochrome,
    /// The icon theme's full-color icons.
    Color,
}

/// The shape every app icon in the launcher and the dock sits on, so icons
/// drawn as squares, circles and odd silhouettes read as one set.
#[derive(Copy, Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum AppIconShape {
    /// A rounded square with soft, continuous corners.
    #[default]
    Squircle,
    Circle,
    /// Each icon as its theme draws it.
    Original,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct AppearanceConfig {
    /// Icon theme name; `None` follows GTK's `gtk-icon-theme-name`.
    pub icon_theme: Option<String>,
    /// Mandara's icon set (Colloid) was offered once: installed where it was
    /// missing and used unless `icon_theme` was set. Never again after that.
    pub icons_offered: bool,
    pub bar_icons: IconStyle,
    pub launcher_icons: IconStyle,
    /// The launcher button's icon: a bundled Mandara icon name, `distro`
    /// (the distribution logo), an icon-theme name, or an image path.
    pub launcher_icon: String,
    /// The plate every app icon sits on in the launcher and the dock.
    pub app_icon_shape: AppIconShape,
}

impl Default for AppearanceConfig {
    fn default() -> Self {
        Self {
            icon_theme: None,
            icons_offered: false,
            bar_icons: IconStyle::Monochrome,
            launcher_icons: IconStyle::Color,
            launcher_icon: "mandara".into(),
            app_icon_shape: AppIconShape::Squircle,
        }
    }
}

/// Language for shell text.
#[derive(Copy, Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum Locale {
    /// Follow `LC_ALL` / `LC_MESSAGES` / `LANG`; English when unsupported.
    #[default]
    Auto,
    English,
    Arabic,
    Spanish,
    French,
    Chinese,
    Turkish,
    Japanese,
    German,
    Russian,
    Hindi,
    Indonesian,
    Persian,
    Korean,
    Urdu,
    Bengali,
    Portuguese,
    Marathi,
    Vietnamese,
    Telugu,
    Swahili,
    Italian,
}

impl Locale {
    /// The interface language (`Auto` resolved from the environment).
    pub fn lang(self) -> mandara_i18n::Lang {
        use mandara_i18n::Lang;
        match self {
            Locale::Auto => Lang::from_env(),
            Locale::English => Lang::En,
            Locale::Arabic => Lang::Ar,
            Locale::Spanish => Lang::Es,
            Locale::French => Lang::Fr,
            Locale::Chinese => Lang::Zh,
            Locale::Turkish => Lang::Tr,
            Locale::Japanese => Lang::Ja,
            Locale::German => Lang::De,
            Locale::Russian => Lang::Ru,
            Locale::Hindi => Lang::Hi,
            Locale::Indonesian => Lang::Id,
            Locale::Persian => Lang::Fa,
            Locale::Korean => Lang::Ko,
            Locale::Urdu => Lang::Ur,
            Locale::Bengali => Lang::Bn,
            Locale::Portuguese => Lang::Pt,
            Locale::Marathi => Lang::Mr,
            Locale::Vietnamese => Lang::Vi,
            Locale::Telugu => Lang::Te,
            Locale::Swahili => Lang::Sw,
            Locale::Italian => Lang::It,
        }
    }

    pub fn from_lang(lang: mandara_i18n::Lang) -> Locale {
        use mandara_i18n::Lang;
        match lang {
            Lang::En => Locale::English,
            Lang::Ar => Locale::Arabic,
            Lang::Es => Locale::Spanish,
            Lang::Fr => Locale::French,
            Lang::Zh => Locale::Chinese,
            Lang::Tr => Locale::Turkish,
            Lang::Ja => Locale::Japanese,
            Lang::De => Locale::German,
            Lang::Ru => Locale::Russian,
            Lang::Hi => Locale::Hindi,
            Lang::Id => Locale::Indonesian,
            Lang::Fa => Locale::Persian,
            Lang::Ko => Locale::Korean,
            Lang::Ur => Locale::Urdu,
            Lang::Bn => Locale::Bengali,
            Lang::Pt => Locale::Portuguese,
            Lang::Mr => Locale::Marathi,
            Lang::Vi => Locale::Vietnamese,
            Lang::Te => Locale::Telugu,
            Lang::Sw => Locale::Swahili,
            Lang::It => Locale::Italian,
        }
    }

    /// The interface is in Arabic (Arabic names, Eastern Arabic digits,
    /// the Arab-world weekend). Persian and Urdu are right to left too but
    /// not Arabic: see [`Self::is_rtl`].
    pub fn is_arabic(self) -> bool {
        self.lang() == mandara_i18n::Lang::Ar
    }

    /// Right-to-left interface (Arabic, Persian, Urdu).
    pub fn is_rtl(self) -> bool {
        self.lang().is_rtl()
    }
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct GeneralConfig {
    pub locale: Locale,
    /// 24-hour clock (`false` → 12-hour with AM/PM).
    pub clock_24h: bool,
    /// First day of the week in calendars (`monday` / `sunday` / `saturday`).
    pub week_start: WeekStart,
    /// The supervisor restarts the shell after a crash. Off: a crash (or
    /// `kill`) ends Mandara for good.
    pub auto_restart: bool,
    /// Measurement system for temperatures and speeds (weather, sensors).
    pub units: Units,
    /// On-screen displays for volume, microphone, brightness, keyboard
    /// layout and Caps Lock changes.
    pub osd: bool,
    /// Where on-screen displays appear.
    pub osd_position: OsdPosition,
    /// Mandara's polkit authentication agent answers admin-password prompts
    /// (only registered when no other agent is running).
    pub polkit_agent: bool,
    /// Mandara answers gnome-keyring's unlock / new-keyring password prompts
    /// (the Secret Service system prompter); skipped while another
    /// prompter such as GNOME Shell owns the name.
    pub keyring_prompt: bool,
    /// Width of the polkit and keyring password dialogs (logical px).
    pub auth_dialog_width: f32,
    /// Mandara's KeePassXC unlock dialog (quick settings, launcher,
    /// `mandara msg keepassxc unlock`). The password is handed to
    /// KeePassXC over the session bus in clear text (only programs running
    /// as you can read it).
    pub keepassxc_prompt: bool,
    /// After login, ask for the KeePassXC password when KeePassXC is
    /// running with a locked database.
    pub keepassxc_ask_at_login: bool,
    /// Logind lock requests (`loginctl lock-session`, idle daemons, the
    /// session menu's Lock) open Mandara's lock screen.
    pub lock_screen: bool,
    /// Offline mode: Mandara makes no network requests of its own (weather,
    /// lyrics, Wallhaven, marketplace, public IP, update news…).
    pub offline: bool,
}

impl GeneralConfig {
    /// [`Self::auth_dialog_width`] clamped to its range.
    pub fn auth_dialog_width(&self) -> f32 {
        let (lo, hi) = defaults::AUTH_DIALOG_WIDTH_RANGE;
        if self.auth_dialog_width.is_finite() {
            self.auth_dialog_width.clamp(lo, hi)
        } else {
            defaults::AUTH_DIALOG_WIDTH_PX
        }
    }
}

impl Default for GeneralConfig {
    fn default() -> Self {
        Self {
            locale: Locale::Auto,
            clock_24h: true,
            week_start: WeekStart::Monday,
            auto_restart: true,
            units: Units::Metric,
            osd: true,
            osd_position: OsdPosition::Bottom,
            polkit_agent: true,
            keyring_prompt: true,
            auth_dialog_width: defaults::AUTH_DIALOG_WIDTH_PX,
            keepassxc_prompt: true,
            keepassxc_ask_at_login: false,
            lock_screen: true,
            offline: false,
        }
    }
}

/// Mandara's own updates (`mandara update`, Studio → About): binary
/// patches first, the full download as the fallback.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct UpdatesConfig {
    /// Check for new Mandara releases in the background and announce each
    /// new version once (a notification; quiet modes apply).
    pub self_check: bool,
    /// Hours between automatic checks (at least one).
    pub check_interval_hours: u32,
    /// Also check installed marketplace plugins.
    pub plugins: bool,
}

impl UpdatesConfig {
    /// Default hours between automatic checks.
    pub const DEFAULT_INTERVAL_HOURS: u32 = 12;
    const SECS_PER_HOUR: u64 = 3600;

    /// The interval between automatic checks.
    pub fn interval(&self) -> std::time::Duration {
        std::time::Duration::from_secs(
            u64::from(self.check_interval_hours.max(1)) * Self::SECS_PER_HOUR,
        )
    }
}

impl Default for UpdatesConfig {
    fn default() -> Self {
        Self {
            self_check: true,
            check_interval_hours: Self::DEFAULT_INTERVAL_HOURS,
            plugins: true,
        }
    }
}

/// Screen position of on-screen displays (always clear of the bar).
#[derive(Copy, Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum OsdPosition {
    #[default]
    Bottom,
    Top,
    Center,
    /// Vertical pill on the left / right edge.
    Left,
    Right,
}

impl OsdPosition {
    /// Left / right OSDs are drawn as vertical pills.
    pub fn is_vertical(self) -> bool {
        matches!(self, OsdPosition::Left | OsdPosition::Right)
    }
}

/// Measurement system: Metric (°C, km/h) or Imperial (°F, mph).
#[derive(Copy, Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum Units {
    #[default]
    Metric,
    Imperial,
}

impl Units {
    pub fn is_imperial(self) -> bool {
        self == Units::Imperial
    }

    /// A Celsius reading in this system: `(value, "°C" | "°F")`.
    pub fn temperature(self, celsius: f32) -> (f32, &'static str) {
        match self {
            Units::Metric => (celsius, "°C"),
            Units::Imperial => (
                celsius * FAHRENHEIT_PER_CELSIUS + FAHRENHEIT_AT_ZERO_CELSIUS,
                "°F",
            ),
        }
    }

    /// A rounded temperature with its unit (`23°C`, `73°F`).
    pub fn format_temperature(self, celsius: f32) -> String {
        let (v, unit) = self.temperature(celsius);
        format!("{}{unit}", v.round() as i32)
    }

    /// A rounded temperature with a bare degree sign (`23°`), for compact
    /// readouts where the unit is clear from context.
    pub fn format_degrees(self, celsius: f32) -> String {
        format!("{}°", self.temperature(celsius).0.round() as i32)
    }

    /// A km/h speed in this system: `(value, "km/h" | "mph")`.
    pub fn speed(self, kmh: f32) -> (f32, &'static str) {
        match self {
            Units::Metric => (kmh, "km/h"),
            Units::Imperial => (kmh / KM_PER_MILE, "mph"),
        }
    }
}

#[derive(Copy, Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum WeekStart {
    #[default]
    Monday,
    Sunday,
    Saturday,
}

/// Plugin enablement and per-plugin settings.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct PluginsConfig {
    /// The built-in default set this table was written for (see
    /// [`crate::upgrade`]). Missing in a file written before the field
    /// existed (0.1: almost every built-in on), so the upgrade can keep
    /// those plugins on; a fresh config carries the current version.
    #[serde(default)]
    pub defaults_version: u32,
    /// Third-party (or default-off) plugins the user switched on.
    pub enabled: Vec<String>,
    /// Plugins the user switched off (including shipped ones).
    pub disabled: Vec<String>,
    /// Built-in plugins the user removed ("uninstalled"): off, taken out of
    /// every layout and listed under "Removed Mandara plugins" until
    /// restored. Built-ins are compiled in, so this is how they go away.
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub removed: Vec<String>,
    /// Where each removed plugin sat, so restoring puts it back there.
    #[serde(skip_serializing_if = "BTreeMap::is_empty")]
    pub removed_places: BTreeMap<String, Vec<LayoutSlot>>,
    /// Free-form settings tables keyed by plugin id, e.g.
    /// `[plugins.settings.prayer-times] latitude = 31.2`.
    pub settings: BTreeMap<String, toml::Table>,
    /// What the person granted each third-party plugin (Studio → Plugins →
    /// the plugin → Permissions), e.g. `[plugins.grants.moon-phase]
    /// capabilities = ["media.read"]`. Revoking keeps its internal generation; the
    /// shell checks every request against this table when it arrives.
    #[serde(skip_serializing_if = "BTreeMap::is_empty")]
    pub grants: BTreeMap<String, PluginGrant>,
    /// A mark of each plugin's latest switch-off or removal that only grows
    /// (its time, in microseconds), kept by [`crate::ConfigStore::update`]
    /// (`plugin_switches`). Studio compares it to notice a switch-off it
    /// never saw, such as off and straight back on from the terminal, even
    /// one made while it switched the same plugin itself. Machine-local,
    /// like the switches.
    #[serde(skip_serializing_if = "BTreeMap::is_empty")]
    pub switch_offs: BTreeMap<String, u64>,
}

/// The person's grants for one third-party plugin.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct PluginGrant {
    /// Internal permission generation, shared with Studio to reject stale requests.
    #[serde(default, skip_serializing_if = "grant_generation_is_zero")]
    pub generation: u64,
    /// Granted capability names (`media.read`, `net:api.example.com`, …);
    /// only ones the plugin declares count.
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub capabilities: Vec<String>,
    /// Folders chosen for its `files.folders` capability.
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub folders: Vec<std::path::PathBuf>,
}

impl PluginGrant {
    /// TOML integers are signed 64-bit. The last value is reserved to refuse exhausted grants.
    pub const EXHAUSTED_GENERATION: u64 = i64::MAX as u64;
    pub fn is_empty(&self) -> bool {
        self.capabilities.is_empty() && self.folders.is_empty()
    }
}

fn grant_generation_is_zero(generation: &u64) -> bool {
    *generation == 0
}

/// A layout list that holds plugin ids.
#[derive(Copy, Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum LayoutLane {
    BarLeft,
    BarCenter,
    BarRight,
    Sidebar,
}

impl LayoutLane {
    pub const ALL: [LayoutLane; 4] = [
        LayoutLane::BarLeft,
        LayoutLane::BarCenter,
        LayoutLane::BarRight,
        LayoutLane::Sidebar,
    ];
}

/// One position of a plugin in a layout list.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct LayoutSlot {
    pub lane: LayoutLane,
    pub index: usize,
    /// The bar a bar lane sits on (empty: the primary bar, as slots saved
    /// before multiple bars did). Restoring puts the plugin back on the bar
    /// it came from, unless that bar no longer exists.
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub bar: String,
    /// The sidebar tab (index into `sidebar.tabs`) of a sidebar slot.
    #[serde(default, skip_serializing_if = "is_zero")]
    pub tab: usize,
}

fn is_zero(n: &usize) -> bool {
    *n == 0
}

/// The sidebar lane of a config without tabs (never the case once loaded).
static NO_CARDS: Vec<String> = Vec::new();

impl LayoutSlot {
    /// A slot in a bar lane, or in the first sidebar tab.
    pub const fn new(lane: LayoutLane, index: usize) -> Self {
        Self {
            lane,
            index,
            bar: String::new(),
            tab: 0,
        }
    }
}

impl Default for PluginsConfig {
    fn default() -> Self {
        Self {
            defaults_version: crate::upgrade::PLUGIN_DEFAULTS_VERSION,
            enabled: Vec::new(),
            disabled: Vec::new(),
            removed: Vec::new(),
            removed_places: BTreeMap::new(),
            settings: BTreeMap::new(),
            grants: BTreeMap::new(),
            switch_offs: BTreeMap::new(),
        }
    }
}

impl PluginsConfig {
    /// The mark of plugin `id`'s latest switch-off or removal, 0 if none
    /// (see [`PluginsConfig::switch_offs`]).
    pub fn switch_offs(&self, id: &str) -> u64 {
        self.switch_offs.get(id).copied().unwrap_or(0)
    }

    /// Whether the opt-in plugin `id` is switched on: listed as enabled and
    /// neither disabled nor removed. Only meaningful for plugins that ship
    /// switched off (for the rest, ask the plugin registry), and usable
    /// where the registry isn't, such as the compositor emitters.
    pub fn opted_in(&self, id: &str) -> bool {
        self.enabled.iter().any(|e| e == id)
            && !self.disabled.iter().any(|d| d == id)
            && !self.is_removed(id)
    }

    /// The capabilities granted to plugin `id` (empty when none).
    pub fn granted(&self, id: &str) -> &[String] {
        self.grants
            .get(id)
            .map(|g| g.capabilities.as_slice())
            .unwrap_or_default()
    }

    /// Folders granted to plugin `id` for `files.folders`.
    pub fn granted_folders(&self, id: &str) -> &[std::path::PathBuf] {
        self.grants
            .get(id)
            .map(|g| g.folders.as_slice())
            .unwrap_or_default()
    }

    /// Grants or revokes `capability` for plugin `id`. Revoking the last
    /// grant removes the plugin's entry. Returns whether it changed.
    pub fn set_granted(&mut self, id: &str, capability: &str, on: bool) -> bool {
        let entry = self.grants.entry(id.to_string()).or_default();
        let had = entry.capabilities.iter().any(|c| c == capability);
        if on && !had {
            entry.capabilities.push(capability.to_string());
        } else if !on && had {
            entry.capabilities.retain(|c| c != capability);
        }
        if entry.is_empty() {
            self.grants.remove(id);
        }
        on != had
    }

    /// Whether `id` was removed (see [`PluginsConfig::removed`]).
    pub fn is_removed(&self, id: &str) -> bool {
        self.removed.iter().any(|r| r == id)
    }

    /// Reads a typed setting for `plugin`, falling back to `default`.
    pub fn setting<T: serde::de::DeserializeOwned>(
        &self,
        plugin: &str,
        key: &str,
        default: T,
    ) -> T {
        self.setting_or_else(plugin, key, || default)
    }

    /// Reads a typed setting, constructing its fallback only when the key is
    /// absent or its value cannot be deserialized as `T`.
    pub fn setting_or_else<T: serde::de::DeserializeOwned>(
        &self,
        plugin: &str,
        key: &str,
        default: impl FnOnce() -> T,
    ) -> T {
        self.settings
            .get(plugin)
            .and_then(|t| t.get(key))
            .and_then(|v| v.clone().try_into().ok())
            .unwrap_or_else(default)
    }

    /// Borrows a string setting from this config snapshot. Missing keys and
    /// non-string values return `None`; no fallback or owned String is created.
    pub fn setting_str(&self, plugin: &str, key: &str) -> Option<&str> {
        self.settings.get(plugin)?.get(key)?.as_str()
    }
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct ThemeConfig {
    /// Light / dark appearance for preset themes (wallpaper sources carry
    /// their own `dark` flag).
    pub mode: ThemeMode,
    pub source: ThemeSource,
    pub adjustments: PaletteAdjustments,
    /// Crossfade length when the palette changes, in milliseconds.
    pub transition_ms: u64,
    /// The catalog theme in use before switching to wallpaper colors, so
    /// turning "match colors" off restores it.
    pub last_preset: Option<String>,
    /// Who decides `mode`: you, the desktop's preference, or the clock.
    pub auto: ThemeAuto,
    /// Daily schedule (`HH:MM`, local time) for [`ThemeAuto::Schedule`].
    pub light_at: String,
    pub dark_at: String,
    /// Keep the desktop's light/dark preference in step with `mode`, both
    /// ways: the shell sets the desktop's color scheme (and a GTK theme's
    /// own light or dark variant), and a change made outside the shell is
    /// followed by the shell.
    pub sync_system: bool,
    /// Write the palette to `$XDG_RUNTIME_DIR/desktop-colors.toml` for apps
    /// that draw their own controls (the desktop-colors format, version 1).
    /// Only the shell writes it; switched off, the file is removed.
    pub desktop_colors: bool,
}

impl Default for ThemeConfig {
    fn default() -> Self {
        Self {
            mode: ThemeMode::Dark,
            source: ThemeSource::default(),
            adjustments: PaletteAdjustments::default(),
            transition_ms: defaults::THEME_TRANSITION_MS,
            last_preset: None,
            auto: ThemeAuto::Manual,
            light_at: "07:00".into(),
            dark_at: "19:00".into(),
            sync_system: defaults::THEME_SYNC_SYSTEM,
            desktop_colors: defaults::THEME_DESKTOP_COLORS,
        }
    }
}

/// Automatic light/dark switching. Automatic changes happen only when the
/// desired mode changes, so a manual toggle in between is kept until then.
#[derive(Copy, Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum ThemeAuto {
    #[default]
    Manual,
    /// Follow the desktop's color-scheme preference (XDG portal).
    System,
    /// Light from `light_at` until `dark_at`, every day.
    Schedule,
}

#[derive(Copy, Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum ThemeMode {
    #[default]
    Dark,
    Light,
}

impl ThemeMode {
    pub fn is_dark(self) -> bool {
        matches!(self, ThemeMode::Dark)
    }

    pub fn toggled(self) -> Self {
        match self {
            ThemeMode::Dark => ThemeMode::Light,
            ThemeMode::Light => ThemeMode::Dark,
        }
    }
}

/// Visual arrangement of the top bar.
#[derive(Copy, Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum BarLayout {
    /// A slim full-width frame flush with the screen edge; panels pour out of
    /// it with concave flares (the default).
    #[default]
    MinimalEdge,
    /// Separate chromatic-glass pills floating under the screen edge.
    FloatingPills,
    /// One contiguous island that morphs in place.
    ContiguousIsland,
    /// A thin full-width strip (`bar.compact_height`, ~24 px) dense with
    /// mini stats, optionally underlined by a 1 px accent line.
    Hairline,
    /// A single tiny floating pill at the middle of the edge.
    Micro,
    /// A frame hanging from the screen edge, narrower than the screen
    /// (`bar.notch_width`): its ends curve into the edge with concave
    /// shoulders, its far corners are rounded, and panels pour out of it.
    Notch,
}

impl BarLayout {
    pub const ALL: [BarLayout; 6] = [
        BarLayout::MinimalEdge,
        BarLayout::FloatingPills,
        BarLayout::ContiguousIsland,
        BarLayout::Hairline,
        BarLayout::Micro,
        BarLayout::Notch,
    ];

    pub fn display_name(self) -> &'static str {
        match self {
            BarLayout::MinimalEdge => "Edge Frame",
            BarLayout::FloatingPills => "Glass Pills",
            BarLayout::ContiguousIsland => "Island",
            BarLayout::Hairline => "Hairline",
            BarLayout::Micro => "Micro Pill",
            BarLayout::Notch => "Notch",
        }
    }

    /// Whether panels hang from the bar (vs. morphing out of a floating pill).
    pub fn is_attached(self) -> bool {
        matches!(
            self,
            BarLayout::MinimalEdge | BarLayout::Hairline | BarLayout::Notch
        )
    }

    /// Spans the whole edge (the edge frame, the hairline): the styles that
    /// can float clear of it (`bar.floating_frame`).
    pub fn is_full_width(self) -> bool {
        matches!(self, BarLayout::MinimalEdge | BarLayout::Hairline)
    }

    /// Styles drawn at `bar.compact_height` instead of `bar.height`.
    pub fn is_compact(self) -> bool {
        matches!(self, BarLayout::Hairline | BarLayout::Micro)
    }

    pub fn next(self) -> BarLayout {
        let i = BarLayout::ALL.iter().position(|l| *l == self).unwrap_or(0);
        BarLayout::ALL[(i + 1) % BarLayout::ALL.len()]
    }
}

#[derive(Copy, Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum BarPosition {
    #[default]
    Top,
    Bottom,
    /// A slim vertical bar along the left edge (`bar.vertical_width` wide;
    /// drawn as the edge frame whatever `bar.layout` says).
    Left,
    Right,
}

impl BarPosition {
    pub const ALL: [BarPosition; 4] = [
        BarPosition::Top,
        BarPosition::Bottom,
        BarPosition::Left,
        BarPosition::Right,
    ];

    /// A side bar (left / right edge).
    pub fn is_vertical(self) -> bool {
        matches!(self, BarPosition::Left | BarPosition::Right)
    }

    pub fn display_name(self) -> &'static str {
        match self {
            BarPosition::Top => "Top",
            BarPosition::Bottom => "Bottom",
            BarPosition::Left => "Left",
            BarPosition::Right => "Right",
        }
    }
}

/// Row mode for the pills of a horizontal `FloatingPills` bar.
#[derive(Copy, Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum BarPillRows {
    /// One row per pill (the default).
    #[default]
    Single,
    /// Two balanced rows whenever a pill holds two or more items.
    Double,
    /// Wrap to two rows automatically when horizontal space gets tight
    /// (including to make room for an inline bottom dock).
    Auto,
}

impl BarPillRows {
    pub const ALL: [BarPillRows; 3] = [BarPillRows::Single, BarPillRows::Double, BarPillRows::Auto];
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct BarConfig {
    /// Editable label shown in Studio (the id is the `[bars]` key and never
    /// changes).
    pub name: String,
    /// Persistent visibility. A hidden bar keeps its settings and takes no
    /// space on screen.
    pub enabled: bool,
    /// Which outputs this bar shows on (`[displays.surfaces.bar]` of older
    /// configs is moved here for the primary on load).
    pub displays: crate::outputs::ScreenSet,
    pub layout: BarLayout,
    pub position: BarPosition,
    /// Bar height in logical pixels. Mandara favours slim bars.
    pub height: f32,
    /// Gap between the screen edge and the pills.
    pub edge_gap: f32,
    /// Whether horizontal `FloatingPills` pills stay on one row, always wrap
    /// onto two balanced rows, or wrap automatically when space runs tight.
    pub pill_rows: BarPillRows,
    /// Horizontal inset of the outermost pills.
    pub side_gap: f32,
    pub corner_radius: f32,
    /// Concave flare radius where the edge frame meets the screen sides and
    /// where panels meet the bar.
    pub flare_radius: f32,
    /// Bottom corner radius of panels / the expanded dashboard.
    pub panel_radius: f32,
    pub show_seconds: bool,
    /// Plugin ids per zone, in order.
    /// Opacity of the bar's own background (strip, pills, island), 0–1.
    pub opacity: f32,
    /// Blur what shows through the bar and the panels that open from it
    /// (needs a compositor that can: `ext-background-effect` or KDE's blur).
    pub blur: bool,
    pub left: Vec<String>,
    pub center: Vec<String>,
    pub right: Vec<String>,
    /// Slide the bar away (always / while windows overlap / fullscreen).
    pub auto_hide: crate::desktop::BarAutoHide,
    /// Clicks on empty bar space reach the windows below (no main menu on
    /// right-click there).
    pub click_through: bool,
    /// What right-clicking empty bar space opens (the main menu, the
    /// desktop's menu, the shortcuts menu, or nothing).
    pub right_click: crate::surfaces::BarRightClick,
    /// A right-click in the gaps of a split bar (between and around its
    /// pills, island or tiles, anywhere in the strip the bar takes along
    /// its edge) opens the main menu too, instead of the desktop's menu.
    /// Off (the default), the gaps are the desktop. See
    /// [`ShellConfig::bar_gaps_open_menu`].
    pub right_click_gaps: bool,
    /// Keep the bar above fullscreen windows (overlay layer; applies after
    /// a restart).
    pub over_fullscreen: bool,
    /// Legacy: outputs (connector names, comma-separated) that showed the
    /// bar. Superseded by `[displays.surfaces.bar]`; still honoured while
    /// that is at its default ([`ShellConfig::bar_on_output`]) and moved
    /// there on load ([`ShellConfig::migrate_legacy`]).
    #[serde(skip_serializing_if = "String::is_empty")]
    pub monitors: String,
    /// Horizontal padding inside each chip, around the plugin's content.
    pub chip_padding: f32,
    /// Gap between neighbouring chips of a zone.
    pub chip_spacing: f32,
    /// Share of the accent mixed into the bar fill (0 = neutral surface).
    pub tint: f32,
    /// Width of the specular glass rim (pills, island, floating frame).
    pub rim_width: f32,
    /// Strength of the rim's highlight and shade.
    pub rim_intensity: f32,
    /// A soft shadow under floating bar styles.
    pub shadow: bool,
    pub shadow_strength: f32,
    /// Size of bar text relative to the interface text size.
    pub text_scale: f32,
    /// Size of bar icons relative to their designed size.
    pub icon_scale: f32,
    /// Where the center zone sits.
    pub center_align: crate::surfaces::BarCenterAlign,
    /// What separates neighbouring chips.
    pub separator: crate::surfaces::BarSeparator,
    /// Edge frame only: float the frame clear of the screen edges (edge and
    /// side gaps) with rounded corners instead of spanning the edge.
    pub floating_frame: bool,
    /// Height of the compact styles (hairline, micro pill).
    pub compact_height: f32,
    /// Notch only: the share of the screen edge it spans.
    pub notch_width: f32,
    /// Each zone of an attached bar sits on a soft capsule of its own.
    pub capsules: bool,
    /// Hairline: a 1 px accent line along the bar's inner edge.
    pub accent_line: bool,
    /// Width of a left / right bar.
    pub vertical_width: f32,
    /// A thin border around the whole display, joined to a side bar
    /// (reserves nothing beyond the bar itself).
    pub screen_frame: bool,
    pub frame_thickness: f32,
    /// Bar items light up softly under the pointer.
    pub hover_highlight: bool,
    /// Weight of bar text (CSS scale, 100–900); 0 follows the interface
    /// weight (`typography.weight`).
    pub font_weight: u16,
    /// Each bar item sits on a capsule of its own (any style).
    pub item_capsules: bool,
    /// Plugin ids that wear a capsule even when [`Self::item_capsules`] is
    /// off. Ignored for an id that is not on the bar.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub item_capsule: Vec<String>,
    /// How single items differ from the rest (`[bars.<bar>.item_looks.<id>]`).
    #[serde(default)]
    pub item_looks: crate::bar_item_look::ItemLooks,
    /// Colour of the group and item capsules.
    pub capsule_fill: crate::surfaces::BarCapsuleFill,
    /// Strength of the capsule fill (multiplier of its shipped alpha).
    pub capsule_strength: f32,
    /// A hairline outline around each capsule.
    pub capsule_outline: bool,
    /// Extra space the bar keeps between itself and windows (added to its
    /// reserved zone).
    pub window_gap: f32,
    /// What scrolling over empty bar space does.
    pub scroll: crate::surfaces::BarScrollAction,
    /// What a middle click on empty bar space does (the hot-corner actions).
    pub middle_click: crate::desktop::Corner,
    /// The shape of item capsules (wider-than-tall items).
    pub item_shape: crate::surfaces::BarItemShape,
    /// The shape of icon-sized items (`match`: the item shape); any other
    /// shape also makes them square.
    pub icon_shape: crate::surfaces::BarIconShape,
    /// The colour of icon-sized items (`match`: the capsule colour).
    pub icon_fill: crate::surfaces::BarIconFill,
    /// Space between the items and the bar's long edges.
    pub item_inset: f32,
    /// The bar style preset that set this look (Studio → Bars → Presets,
    /// `bar style`); picking another preset puts back what it changed.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub style: Option<crate::bar_styles::BarStyle>,
    /// What that style did to the items it kept, so the next preset puts
    /// them back.
    #[serde(skip_serializing_if = "crate::bar_styles::StyleItems::is_empty")]
    pub style_items: crate::bar_styles::StyleItems,
    /// The items the last preset or Look laid out on the bars (`None`:
    /// nothing recorded yet), so the next one takes exactly those away and
    /// the items you added stay ([`crate::bar_items`]).
    #[serde(skip_serializing_if = "Option::is_none")]
    pub layout_items: Option<Vec<crate::bar_styles::ItemPlace>>,
    /// Items you placed or moved yourself (Studio's bar builder):
    /// they stay through every preset and Look.
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub yours: Vec<String>,
    /// Items that were already on the bars, not yours, when the first
    /// preset or Look was recorded and that it left in place (a side bar's
    /// shipped items): never counted as yours, never taken away.
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub preset_kept: Vec<String>,
    /// Items that don't show for now: they stay in their zone, so showing
    /// one again puts it back where it was.
    pub hidden_items: Vec<String>,
    /// Its form before Material ([`crate::language::BarForm`]), given back
    /// with another design language.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub own_form: Option<crate::language::BarForm>,
}

impl BarConfig {
    /// The items of `zone` (one of this bar's) that show, in order.
    pub fn shown<'a>(&'a self, zone: &'a [String]) -> impl Iterator<Item = &'a String> {
        shown_items(zone, &self.hidden_items)
    }

    /// Whether `id` sits on this bar and shows.
    pub fn shows_item(&self, id: &str) -> bool {
        [&self.left, &self.center, &self.right].into_iter().any(|zone| self.shown(zone).any(|x| x == id))
    }

    /// Corner radius of the bar's own shape for its style, before the
    /// global roundness: the pills or the island, the hover chips of the
    /// edge frame (capped at half their height), the floating frame.
    pub fn shape_radius(&self) -> f32 {
        surfaces::ranges::BAR_PILL_RADIUS.clamp(self.corner_radius, defaults::BAR_CORNER_RADIUS_PX)
    }

    /// Whether the edge frame floats clear of the screen edges.
    pub fn frame_floats(&self) -> bool {
        self.layout.is_full_width() && self.floating_frame
    }

    /// Notch: the share of the edge it spans.
    pub fn notch_width(&self) -> f32 {
        surfaces::ranges::BAR_NOTCH_WIDTH
            .clamp(self.notch_width, surfaces::defaults::BAR_NOTCH_WIDTH)
    }

    pub fn chip_padding(&self) -> f32 {
        surfaces::ranges::BAR_CHIP_PADDING
            .clamp(self.chip_padding, surfaces::defaults::BAR_CHIP_PADDING_PX)
    }

    pub fn chip_spacing(&self) -> f32 {
        surfaces::ranges::BAR_CHIP_SPACING
            .clamp(self.chip_spacing, surfaces::defaults::BAR_CHIP_SPACING_PX)
    }

    pub fn text_scale(&self) -> f32 {
        surfaces::ranges::BAR_TEXT_SCALE.clamp(self.text_scale, 1.0)
    }

    pub fn icon_scale(&self) -> f32 {
        surfaces::ranges::BAR_ICON_SCALE.clamp(self.icon_scale, 1.0)
    }

    /// The capsule fill's strength, clamped.
    pub fn capsule_strength(&self) -> f32 {
        surfaces::ranges::INTENSITY.clamp(self.capsule_strength, 1.0)
    }

    /// Extra reserved space toward windows, clamped.
    pub fn window_gap(&self) -> f32 {
        surfaces::ranges::BAR_WINDOW_GAP.clamp(self.window_gap, 0.0)
    }

    /// Bar text weight: its own when set (clamped to the CSS scale), else
    /// `interface` (the typography weight).
    pub fn font_weight(&self, interface: u16) -> u16 {
        if self.font_weight == 0 {
            interface
        } else {
            self.font_weight.clamp(
                surfaces::defaults::FONT_WEIGHT_MIN,
                surfaces::defaults::FONT_WEIGHT_MAX,
            )
        }
    }

    /// The style actually drawn: a side bar is always the edge frame.
    pub fn effective_layout(&self) -> BarLayout {
        if self.position.is_vertical() {
            BarLayout::MinimalEdge
        } else {
            self.layout
        }
    }

    pub fn compact_height(&self) -> f32 {
        surfaces::ranges::BAR_COMPACT_HEIGHT.clamp(
            self.compact_height,
            surfaces::defaults::BAR_COMPACT_HEIGHT_PX,
        )
    }

    pub fn vertical_width(&self) -> f32 {
        surfaces::ranges::BAR_VERTICAL_WIDTH.clamp(
            self.vertical_width,
            surfaces::defaults::BAR_VERTICAL_WIDTH_PX,
        )
    }

    /// The items' inset from the bar's long edges, clamped.
    pub fn item_inset(&self) -> f32 {
        surfaces::ranges::BAR_ITEM_INSET
            .clamp(self.item_inset, surfaces::defaults::BAR_ITEM_INSET_PX)
    }

    /// Thickness of the screen frame (0 when it is off). A side bar frames
    /// the other three edges; a flush top or bottom edge frame frames the
    /// edges it doesn't cover (drawn only by the full-width styles).
    pub fn frame_thickness(&self) -> f32 {
        if self.screen_frame {
            surfaces::ranges::SCREEN_FRAME
                .clamp(self.frame_thickness, surfaces::defaults::SCREEN_FRAME_PX)
        } else {
            0.0
        }
    }
}

impl Default for BarConfig {
    fn default() -> Self {
        Self {
            name: String::new(),
            enabled: true,
            displays: crate::outputs::ScreenSet::default(),
            layout: BarLayout::default(),
            position: BarPosition::default(),
            height: defaults::BAR_HEIGHT_PX,
            edge_gap: defaults::BAR_EDGE_GAP_PX,
            pill_rows: BarPillRows::Single,
            side_gap: defaults::BAR_SIDE_GAP_PX,
            corner_radius: defaults::BAR_CORNER_RADIUS_PX,
            flare_radius: defaults::BAR_FLARE_RADIUS_PX,
            panel_radius: defaults::PANEL_RADIUS_PX,
            show_seconds: false,
            opacity: 1.0,
            blur: false,
            left: ids(&["launcher", "workspaces", "active-window"]),
            center: ids(&["clock", "media"]),
            right: ids(&[
                "weather",
                "resources",
                "clipboard",
                "screenshot",
                "tray",
                "network",
                "bluetooth",
                "audio",
                "notifications",
                "session",
            ]),
            auto_hide: crate::desktop::BarAutoHide::default(),
            click_through: false,
            right_click: crate::surfaces::BarRightClick::MainMenu,
            right_click_gaps: false,
            over_fullscreen: false,
            monitors: String::new(),
            chip_padding: surfaces::defaults::BAR_CHIP_PADDING_PX,
            chip_spacing: surfaces::defaults::BAR_CHIP_SPACING_PX,
            tint: 0.0,
            rim_width: surfaces::defaults::BAR_RIM_WIDTH_PX,
            rim_intensity: 1.0,
            shadow: false,
            shadow_strength: surfaces::defaults::BAR_SHADOW_STRENGTH,
            text_scale: 1.0,
            icon_scale: 1.0,
            center_align: crate::surfaces::BarCenterAlign::Screen,
            separator: crate::surfaces::BarSeparator::None,
            floating_frame: false,
            compact_height: surfaces::defaults::BAR_COMPACT_HEIGHT_PX,
            notch_width: surfaces::defaults::BAR_NOTCH_WIDTH,
            capsules: false,
            accent_line: true,
            vertical_width: surfaces::defaults::BAR_VERTICAL_WIDTH_PX,
            screen_frame: false,
            frame_thickness: surfaces::defaults::SCREEN_FRAME_PX,
            hover_highlight: true,
            font_weight: 0,
            item_capsules: false,
            item_capsule: Vec::new(),
            item_looks: Default::default(),
            capsule_fill: crate::surfaces::BarCapsuleFill::default(),
            capsule_strength: 1.0,
            capsule_outline: false,
            window_gap: 0.0,
            scroll: crate::surfaces::BarScrollAction::default(),
            middle_click: crate::desktop::Corner::default(),
            item_shape: crate::surfaces::BarItemShape::default(),
            own_form: None,
            icon_shape: crate::surfaces::BarIconShape::default(),
            icon_fill: crate::surfaces::BarIconFill::default(),
            item_inset: surfaces::defaults::BAR_ITEM_INSET_PX,
            style: None,
            style_items: crate::bar_styles::StyleItems::default(),
            layout_items: None,
            yours: Vec::new(),
            preset_kept: Vec::new(),
            hidden_items: Vec::new(),
        }
    }
}

/// The items of a bar's `zone` that aren't among its `hidden` ones.
pub(crate) fn shown_items<'a>(zone: &'a [String], hidden: &'a [String]) -> impl Iterator<Item = &'a String> {
    zone.iter().filter(move |id| !hidden.contains(id))
}

fn ids(list: &[&str]) -> Vec<String> {
    list.iter().map(|s| s.to_string()).collect()
}

/// Opt-in push of Mandara's typefaces to the desktop (fontconfig, GTK, Qt,
/// KDE, browsers). Off by default; per-target switches refine what the
/// master enables.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct FontSyncConfig {
    /// Master switch. When off, Mandara restores anything it wrote.
    pub enabled: bool,
    /// `~/.config/fontconfig/conf.d/50-mandara-fonts.conf` aliases.
    pub fontconfig: bool,
    /// GTK 3 / 4 `settings.ini` and `gsettings` interface fonts.
    pub gtk: bool,
    /// qt5ct / qt6ct `[Fonts]` when those configs already exist.
    pub qt: bool,
    /// `kdeglobals` `[General]` font keys.
    pub kde: bool,
    /// Same fontconfig aliases web browsers honour on Linux.
    pub browsers: bool,
}

impl Default for FontSyncConfig {
    fn default() -> Self {
        // Targets default on so enabling the master covers the desktop in
        // one click; they stay unused while `enabled` is false.
        Self {
            enabled: false,
            fontconfig: true,
            gtk: true,
            qt: true,
            kde: true,
            browsers: true,
        }
    }
}

/// The font library (Studio → Typography → Library).
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct FontLibraryConfig {
    /// The person agreed to browse the online catalogues: opening the
    /// library may fetch the list and the previews of what is on screen.
    /// Off, nothing is contacted.
    pub online: bool,
    /// Font index addresses (https) added to Google Fonts and Noto. They
    /// aren't checked by Mandara, and are shown as such.
    pub sources: Vec<String>,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct TypographyConfig {
    pub ui_font: String,
    pub display_font: String,
    pub arabic_font: String,
    pub mono_font: String,
    /// Extra fallback families for scripts missing from the primary font
    /// (e.g. CJK), tried in order after `arabic_font` and before automatic
    /// per-language fallbacks. Empty = automatic.
    pub fallback_fonts: Vec<String>,
    /// Per-surface families (empty = the interface font; the clocks follow
    /// the display font). Any name works: one that isn't installed falls
    /// back like the families above.
    pub bar_font: String,
    /// Drop-down panels and plugin cards.
    pub panels_font: String,
    /// Mandara Studio itself.
    pub studio_font: String,
    /// The lock screen's text, and its clock.
    pub lock_font: String,
    pub lock_clock_font: String,
    /// Desktop widgets (empty: the display face; a widget's own font wins).
    pub widgets_font: String,
    /// Global UI text scale.
    pub scale: f32,
    /// Weight of body text (CSS scale, 100–900; 400 = regular).
    pub weight: u16,
    /// Weight of large titles and numbers (100–900; 0 = each one's own).
    pub display_weight: u16,
    /// Size of large titles and numbers over the interface's scale.
    pub display_scale: f32,
    /// Push Mandara's families to the rest of the desktop (opt-in).
    pub sync: FontSyncConfig,
}

impl TypographyConfig {
    /// The sizes `display_scale` allows; beyond them titles leave their cards.
    pub const DISPLAY_SCALE: (f32, f32) = (0.8, 1.4);

    /// Weight (0: each title's own) and scale of large titles and numbers,
    /// within bounds.
    pub fn display(&self) -> (u16, f32) {
        let weight = if self.display_weight == 0 { 0 } else { self.display_weight.clamp(100, 900) };
        let (min, max) = Self::DISPLAY_SCALE;
        (weight, if self.display_scale.is_finite() { self.display_scale.clamp(min, max) } else { 1.0 })
    }

    /// `family`, or `fallback` when it is empty.
    pub fn or<'a>(family: &'a str, fallback: &'a str) -> &'a str {
        if family.trim().is_empty() {
            fallback
        } else {
            family.trim()
        }
    }
}

impl Default for TypographyConfig {
    fn default() -> Self {
        Self {
            ui_font: "Inter".into(),
            display_font: "Alexandria".into(),
            arabic_font: "Alexandria".into(),
            mono_font: "CaskaydiaCove Nerd Font Mono".into(),
            fallback_fonts: Vec::new(),
            bar_font: String::new(),
            panels_font: String::new(),
            studio_font: String::new(),
            lock_font: String::new(),
            lock_clock_font: String::new(),
            widgets_font: String::new(),
            scale: 1.0,
            weight: defaults::FONT_WEIGHT_REGULAR,
            display_weight: 0,
            display_scale: 1.0,
            sync: FontSyncConfig::default(),
        }
    }
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct WallpaperConfig {
    /// Mandara draws the wallpaper itself (a background layer per output).
    pub enabled: bool,
    /// The wallpaper picker overlay is available (command, menu, bar item).
    pub picker: bool,
    /// Folder the picker browses (`~` allowed).
    pub directory: String,
    /// Re-derive the theme from each wallpaper you pick.
    pub match_colors: bool,
    /// How the picker lays out wallpapers.
    pub picker_style: PickerStyle,
    /// Tile size multiplier (0.6–1.6).
    pub picker_size: f32,
    /// Carousel: how many times wider the focused tile is than the others.
    pub picker_focus: f32,
    /// Show the focused wallpaper's name.
    pub picker_names: bool,
    pub path: Option<PathBuf>,
    /// Share a copy with Mandara Login, so the login screen shows your
    /// wallpaper when your account is picked
    /// ([`crate::paths::LOGIN_WALLPAPER_DIR`]).
    pub share_with_login: bool,
    pub depth_effect: bool,
    /// Desktop clock anchor as a fraction of the output size.
    pub clock_x: f32,
    pub clock_y: f32,
    pub clock_scale: f32,
    /// Typographic desktop clock drawn on the wallpaper (depth layer 2).
    pub desktop_clock: bool,
    pub clock_style: ClockStyle,
    /// Gregorian + Hijri date pill under the desktop clock.
    pub show_date: bool,
    /// Compact weather summary next to the date.
    pub show_weather: bool,
    /// Subtle ring around the clock reacting to the music playing.
    pub audio_ring: bool,
    /// How the foreground subject drawn over the clock (depth layer 3) is
    /// found: the `wallpaper-depth` plugin's settings.
    pub depth: WallpaperDepth,
    /// Before 0.5: where the subject mask came from (`auto`, `custom`,
    /// `off`). [`crate::upgrade`] turns `off` into `depth_effect = false`,
    /// then drops the key; your own masks always win now.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub depth_mask: Option<DepthMask>,
    /// On Niri, one wallpaper stays in place behind see-through workspaces
    /// (in the Overview, and while switching), instead of a copy on each.
    /// The depth effect rests meanwhile.
    pub still_on_niri: bool,
    pub crossfade_ms: u64,
    /// Before 0.2: browse Wallhaven in the picker. Wallhaven is now the
    /// opt-in `wallhaven` plugin; [`crate::upgrade`] turns a `true` here
    /// into that plugin being on, then drops the key.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub wallhaven: Option<bool>,
    /// Default Wallhaven search; empty = the toplist.
    pub wallhaven_query: String,
    /// `toplist`, `date_added`, `views`, `favorites`, `random` or `relevance`.
    pub wallhaven_sorting: String,
    /// How the image fills the output, and the colour of any bands.
    pub fill: crate::desktop::WallpaperFill,
    pub fill_color: String,
    /// How a new wallpaper replaces the old one.
    pub transition: crate::desktop::WallpaperTransition,
    /// Pick a different effect from [`crate::desktop::WallpaperTransition::RANDOM`]
    /// every time the wallpaper changes (keeps [`Self::transition`] when off).
    pub random_transition: bool,
    /// Where a Ripple or Shatter transition starts.
    pub transition_origin: crate::desktop::TransitionOrigin,
    /// How the Sketch transition draws and fills.
    pub sketch: crate::desktop::SketchOptions,
    /// Light / dark and per-output wallpapers.
    pub variants: crate::desktop::WallpaperVariants,
    pub slideshow: crate::desktop::WallpaperSlideshow,
    /// Video wallpaper playback (pausing, frame rate).
    pub video: crate::desktop::WallpaperVideo,
}

impl Default for WallpaperConfig {
    fn default() -> Self {
        Self {
            enabled: true,
            picker: true,
            // Your Pictures folder's Wallpapers (`~/Imagens/…` in Portuguese).
            directory: crate::paths::default_wallpaper_dir_display(),
            match_colors: false,
            share_with_login: true,
            picker_style: PickerStyle::Slices,
            picker_size: 1.0,
            picker_focus: defaults::WALLPAPER_PICKER_FOCUS,
            picker_names: true,
            path: None,
            depth_effect: true,
            clock_x: defaults::DESKTOP_CLOCK_X,
            clock_y: defaults::DESKTOP_CLOCK_Y,
            clock_scale: 1.0,
            desktop_clock: true,
            clock_style: ClockStyle::default(),
            show_date: true,
            show_weather: true,
            audio_ring: true,
            depth: WallpaperDepth::default(),
            depth_mask: None,
            still_on_niri: false,
            crossfade_ms: defaults::WALLPAPER_CROSSFADE_MS,
            wallhaven: None,
            wallhaven_query: String::new(),
            wallhaven_sorting: "toplist".into(),
            fill: crate::desktop::WallpaperFill::default(),
            fill_color: "#000000".into(),
            transition: crate::desktop::WallpaperTransition::default(),
            random_transition: false,
            transition_origin: crate::desktop::TransitionOrigin::default(),
            sketch: crate::desktop::SketchOptions::default(),
            variants: crate::desktop::WallpaperVariants::default(),
            slideshow: crate::desktop::WallpaperSlideshow::default(),
            video: crate::desktop::WallpaperVideo::default(),
        }
    }
}

impl WallpaperConfig {
    /// The transition for one wallpaper change: a fresh random pick when
    /// [`Self::random_transition`] is on, else [`Self::transition`].
    #[must_use]
    pub fn change_transition(
        &self,
        last: Option<crate::desktop::WallpaperTransition>,
        seed: u64,
    ) -> crate::desktop::WallpaperTransition {
        if self.random_transition {
            crate::desktop::next_transition(last, seed)
        } else {
            self.transition
        }
    }
}

/// Desktop clock typography.
#[derive(Copy, Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum ClockStyle {
    /// Hours over minutes, large and bold (sits well behind a subject).
    #[default]
    Stacked,
    /// One light `HH:MM` line.
    Classic,
    /// Eastern Arabic numerals in the Arabic face.
    Arabic,
}

/// Where the foreground subject mask came from before 0.5 (read only to
/// upgrade old configs, see [`WallpaperConfig::depth_mask`]).
#[derive(Copy, Clone, Debug, Default, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum DepthMask {
    /// Your mask when there is one, else one generated from the wallpaper.
    #[default]
    Auto,
    /// Only masks you provide (`~/.local/share/mandara/depth_masks/<stem>.png`).
    Custom,
    Off,
}

/// How the wallpaper's subject is found. The two modes exclude each other;
/// a mask you provide (`~/.local/share/mandara/depth_masks/<stem>.png`)
/// wins over both.
#[derive(Copy, Clone, Debug, Default, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum DepthMode {
    /// Mandara's hand-tuned sky / subject segmentation: no download, skips
    /// wallpapers it isn't sure about.
    #[default]
    HandTuned,
    /// A small depth-estimation model (Depth Anything V2 Small), downloaded
    /// once on demand and run once per wallpaper in a low-priority helper.
    Model,
}

/// The `wallpaper-depth` plugin's settings (`[wallpaper.depth]`).
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct WallpaperDepth {
    pub mode: DepthMode,
    /// Model mode: split what is in front of the clock from the background
    /// automatically (per wallpaper).
    pub auto_split: bool,
    /// Model mode with `auto_split` off: how far back the clock sits, from
    /// 0 (only the far background is behind it) to 1 (only the nearest
    /// things pass in front). Bounded by [`defaults::DEPTH_SPLIT_RANGE`].
    pub split: f32,
}

impl Default for WallpaperDepth {
    fn default() -> Self {
        Self {
            mode: DepthMode::default(),
            auto_split: true,
            split: defaults::DEPTH_SPLIT,
        }
    }
}

impl WallpaperDepth {
    /// The manual split clamped to its range, or `None` when automatic.
    pub fn manual_split(&self) -> Option<f32> {
        (!self.auto_split).then(|| {
            self.split
                .clamp(defaults::DEPTH_SPLIT_RANGE.0, defaults::DEPTH_SPLIT_RANGE.1)
        })
    }
}

/// Wallpaper picker layout.
#[derive(Copy, Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum PickerStyle {
    /// Slanted slices around a large preview (Omarchy-style).
    #[default]
    Slices,
    /// Floating cards; the focused one large in the middle.
    Carousel,
    /// Long wedges fanning out from a hub at the top centre, the focused
    /// one widest, pointing straight down.
    Rays,
    /// Tilted cards along a shallow arc at the bottom under a large
    /// preview, over the focused wallpaper blurred.
    Arc,
}

/// The app launcher overlay.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct LauncherConfig {
    pub agent: crate::agent::AgentConfig,
    pub enabled: bool,
    /// Result rows shown at once.
    pub max_results: usize,
    /// `/trigger query` shortcuts typed in the launcher.
    pub commands: Vec<SlashCommand>,
    /// Named multi-step routines (each step a `mandara msg` command).
    pub skills: Vec<Skill>,
    /// Emoji, windows, clipboard, wallpapers, files and actions providers.
    pub providers: crate::workflow::LauncherProviders,
    /// skwird's file names beside the files provider's own.
    pub file_engine: crate::workflow::LauncherFileEngine,
    /// Usage tracking and frecency ranking.
    pub usage: crate::workflow::LauncherUsage,
    /// Desktop ids listed first, in this order, when nothing is typed.
    pub pinned: Vec<String>,
    /// Desktop ids never listed.
    pub hidden: Vec<String>,
    /// Your own name / icon per desktop id.
    pub overrides: BTreeMap<String, crate::workflow::AppOverride>,
    /// Mandara's everyday words for some apps (`Files`, `File manager` and
    /// `Folders` find skwir; `Music`, `Music player` and `Songs` find
    /// Playhead), in English and in Mandara's language. Off: apps match only
    /// their own names and desktop-entry keywords.
    pub app_synonyms: bool,
    /// Size, placement and behaviour.
    pub look: crate::workflow::LauncherLook,
    /// How apps are started (wrapper, systemd scopes, terminal).
    pub launch: crate::workflow::LaunchOptions,
}

impl Default for LauncherConfig {
    fn default() -> Self {
        let cmd = |trigger: &str, title: &str, action: &str, icon: &str| SlashCommand {
            trigger: trigger.into(),
            title: title.into(),
            description: String::new(),
            action: action.into(),
            icon: icon.into(),
        };
        Self {
            enabled: true,
            max_results: defaults::LAUNCHER_MAX_RESULTS,
            commands: vec![
                cmd(
                    "g",
                    mandara_i18n::tk("Search the web"),
                    "url:https://duckduckgo.com/?q={query}",
                    "search",
                ),
                cmd(
                    "yt",
                    mandara_i18n::tk("Search YouTube"),
                    "url:https://www.youtube.com/results?search_query={query}",
                    "play",
                ),
                cmd(
                    "wiki",
                    mandara_i18n::tk("Search Wikipedia"),
                    "url:https://en.wikipedia.org/w/index.php?search={query}",
                    "note",
                ),
                cmd(
                    "gh",
                    mandara_i18n::tk("Search GitHub"),
                    "url:https://github.com/search?q={query}",
                    "grid",
                ),
                cmd(
                    "todo",
                    mandara_i18n::tk("Add a to-do"),
                    "mandara:todo add {query}",
                    "list-check",
                ),
                cmd("note", mandara_i18n::tk("New note"), "mandara:notes add {query}", "note"),
            ],
            skills: vec![
                Skill {
                    name: mandara_i18n::tk("Focus").into(),
                    keyword: String::new(),
                    description: mandara_i18n::tk("Do not disturb on and a Pomodoro started").into(),
                    steps: vec!["notifications dnd on".into(), "pomodoro start".into()],
                    icon: "timer".into(),
                },
                Skill {
                    name: mandara_i18n::tk("Wind down").into(),
                    keyword: String::new(),
                    description: mandara_i18n::tk("Do not disturb off, timer reset, dark appearance").into(),
                    steps: vec![
                        "notifications dnd off".into(),
                        "pomodoro reset".into(),
                        "theme mode dark".into(),
                    ],
                    icon: "moon".into(),
                },
            ],
            providers: Default::default(),
            agent: Default::default(),
            usage: Default::default(),
            pinned: Vec::new(),
            hidden: Vec::new(),
            overrides: BTreeMap::new(),
            app_synonyms: true,
            file_engine: Default::default(),
            look: Default::default(),
            launch: Default::default(),
        }
    }
}

/// A launcher slash command: typing `/trigger words…` runs `action` with
/// `{query}` replaced by the words.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct SlashCommand {
    pub trigger: String,
    pub title: String,
    pub description: String,
    /// `url:<template>` (opens in the browser), `mandara:<command words>`
    /// or `exec:<shell command>`.
    pub action: String,
    /// Bundled icon name.
    pub icon: String,
}

/// A launcher skill, or workflow: steps run in order, called by name or by
/// keyword.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Skill {
    pub name: String,
    /// Typed first in the launcher, it calls the workflow with the words
    /// after it (`{query}`). Empty: found by name only.
    pub keyword: String,
    pub description: String,
    /// Each a `mandara msg` command line (`theme mode dark`), or another
    /// kind of step by its prefix ([`crate::routine::StepKind`]).
    pub steps: Vec<String>,
    pub icon: String,
}

/// Which external apps receive generated theme files. Every one is off
/// until the user turns it on: Mandara writes nothing outside its own
/// folders (`~/.config/mandara`, `~/.cache/mandara`) unless asked.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct IntegrationsConfig {
    pub app_themes: crate::app_themes::AppThemesConfig,
    /// The defaults this table was written for (see [`crate::upgrade`]).
    /// Missing in a file written before the field existed (0.1, when most
    /// apps were themed by default); a fresh config carries the current
    /// version.
    #[serde(default)]
    pub version: u32,
    pub cava: bool,
    pub tmux: bool,
    pub zellij: bool,
    pub spicetify: bool,
    pub ghostty: bool,
    /// A Ghostty-format theme in con's own themes folder.
    pub con: bool,
    pub gtk4: bool,
    pub qt6: bool,
    pub zed: bool,
    pub fuzzel: bool,
    pub btop: bool,
    pub compositor_borders: bool,
    /// Kvantum theme files in `~/.cache/mandara/themes/kvantum/Mandara/`.
    pub kvantum: bool,
    /// Opt-in: link the Kvantum theme into `~/.config/Kvantum` and select it.
    pub kvantum_apply: bool,
    /// Terminal / editor / app colour files (written to
    /// `~/.cache/mandara/themes/` and each app's own themes folder; the
    /// app's main config only gains one include line where it supports it).
    pub kitty: bool,
    pub foot: bool,
    pub alacritty: bool,
    pub wezterm: bool,
    pub helix: bool,
    pub neovim: bool,
    /// Pywalfox-compatible colours for Firefox / Zen (`~/.cache/wal/colors.json`
    /// is never touched; see the README).
    pub firefox: bool,
    /// Vesktop / Vencord QuickCSS theme file.
    pub vesktop: bool,
    /// KDE / Plasma colour scheme (`~/.local/share/color-schemes/Mandara.colors`).
    pub kde: bool,
}

impl Default for IntegrationsConfig {
    fn default() -> Self {
        Self::all(false)
    }
}

impl IntegrationsConfig {
    /// Every integration on or off (the current defaults version).
    pub fn all(on: bool) -> Self {
        Self {
            app_themes: crate::app_themes::AppThemesConfig::default(),
            version: crate::upgrade::INTEGRATIONS_VERSION,
            cava: on,
            tmux: on,
            zellij: on,
            spicetify: on,
            ghostty: on,
            con: on,
            gtk4: on,
            qt6: on,
            zed: on,
            fuzzel: on,
            btop: on,
            compositor_borders: on,
            kvantum: on,
            kvantum_apply: on,
            kitty: on,
            foot: on,
            alacritty: on,
            wezterm: on,
            helix: on,
            neovim: on,
            firefox: on,
            vesktop: on,
            kde: on,
        }
    }

    /// Whether any app outside Mandara is themed (compositor borders live in
    /// Mandara's own drop-in, so they don't count).
    pub fn any_app(&self) -> bool {
        let Self {
            app_themes,
            version: _,
            compositor_borders: _,
            cava,
            tmux,
            zellij,
            spicetify,
            ghostty,
            con,
            gtk4,
            qt6,
            zed,
            fuzzel,
            btop,
            kvantum,
            // `kvantum_apply` only activates the theme written when `kvantum` is on.
            kvantum_apply: _,
            kitty,
            foot,
            alacritty,
            wezterm,
            helix,
            neovim,
            firefox,
            vesktop,
            kde,
        } = self;
        app_themes.any_enabled()
            || [
                cava,
                tmux,
                zellij,
                spicetify,
                ghostty,
                con,
                gtk4,
                qt6,
                zed,
                fuzzel,
                btop,
                kvantum,
                kitty,
                foot,
                alacritty,
                wezterm,
                helix,
                neovim,
                firefox,
                vesktop,
                kde,
            ]
            .into_iter()
            .any(|on| *on)
    }
}

#[cfg(test)]
mod units_tests {
    use super::*;

    #[test]
    fn any_app_ignores_kvantum_apply_without_kvantum() {
        let mut cfg = IntegrationsConfig::default();
        assert!(!cfg.any_app());
        cfg.kvantum_apply = true;
        assert!(!cfg.any_app());
        cfg.kvantum = true;
        assert!(cfg.any_app());
    }

    #[test]
    fn temperature_and_speed_conversions() {
        assert_eq!(Units::Metric.temperature(21.5), (21.5, "°C"));
        let (f, unit) = Units::Imperial.temperature(100.0);
        assert!((f - 212.0).abs() < 1e-4 && unit == "°F");
        assert_eq!(Units::Imperial.format_temperature(-40.0), "-40°F");
        assert_eq!(Units::Metric.format_temperature(22.6), "23°C");
        assert_eq!(Units::Imperial.format_degrees(0.0), "32°");
        let (mph, unit) = Units::Imperial.speed(16.09344);
        assert!((mph - 10.0).abs() < 1e-3 && unit == "mph");
        assert_eq!(Units::Metric.speed(12.0), (12.0, "km/h"));
    }

    #[test]
    fn units_load_and_legacy_fahrenheit_migrates() {
        // Existing configs without the key still load (Metric).
        let cfg: ShellConfig = toml::from_str("[general]\nclock_24h = false\n").unwrap();
        assert_eq!(cfg.general.units, Units::Metric);
        assert_eq!(cfg.units(), Units::Metric);
        let cfg: ShellConfig = toml::from_str("[general]\nunits = \"imperial\"\n").unwrap();
        assert_eq!(cfg.units(), Units::Imperial);
        // The old weather-only toggle still means Imperial.
        let legacy: ShellConfig =
            toml::from_str("[plugins.settings.weather]\nfahrenheit = true\n").unwrap();
        assert_eq!(legacy.general.units, Units::Metric);
        assert_eq!(legacy.units(), Units::Imperial);
        let round = toml::to_string(&ShellConfig::default()).unwrap();
        assert!(round.contains("units = \"metric\""));
    }

    #[test]
    fn legacy_bar_monitors_are_honoured_then_migrated() {
        use crate::outputs::ScreenChoice;
        let mut cfg: ShellConfig =
            toml::from_str("[bar]\nmonitors = \" eDP-1, HDMI-A-1\"\n").unwrap();
        assert!(cfg.migrate_legacy());
        assert!(
            cfg.bar_on_output("eDP-1")
                && cfg.bar_on_output("hdmi-a-1")
                && !cfg.bar_on_output("DP-1")
        );
        assert!(cfg.bar().monitors.is_empty());
        assert_eq!(cfg.bar().displays.show_on, ScreenChoice::Selected);
        assert_eq!(cfg.bar().displays.outputs, ["eDP-1", "HDMI-A-1"]);
        assert!(cfg.bar_on_output("eDP-1") && !cfg.bar_on_output("DP-1"));
        assert!(!cfg.migrate_legacy(), "a second pass changes nothing");
        assert!(
            !toml::to_string(&cfg).unwrap().contains("monitors = \""),
            "the legacy key isn't written back"
        );
        // An explicit assignment wins over the old list.
        let mut cfg: ShellConfig = toml::from_str("[bar]\nmonitors = \"eDP-1\"\n[displays.surfaces.bar]\nshow_on = \"selected\"\noutputs = [\"DP-1\"]\n").unwrap();
        cfg.migrate_legacy();
        assert!(cfg.bar_on_output("DP-1") && !cfg.bar_on_output("eDP-1"));
        assert_eq!(cfg.bar().displays.outputs, ["DP-1"]);
        assert!(cfg.bar().monitors.is_empty());
    }

    #[test]
    fn dock_displays_fall_back_and_migrate() {
        use crate::outputs::ScreenChoice;
        use crate::workflow::DockDisplays;
        let mut cfg = ShellConfig::default();
        cfg.dock.displays = DockDisplays::Primary;
        assert!(
            cfg.dock_on_output("DP-1", 0) && !cfg.dock_on_output("DP-2", 1),
            "legacy: first output"
        );
        assert!(
            !cfg.migrate_legacy(),
            "no main display yet: keep the legacy choice"
        );
        cfg.dock.displays = DockDisplays::Listed;
        cfg.dock.monitors = vec!["HDMI-A-1".into()];
        assert!(cfg.migrate_legacy());
        assert_eq!(cfg.displays.surfaces.dock.show_on, ScreenChoice::Selected);
        assert_eq!(cfg.dock.displays, DockDisplays::All);
        assert!(cfg.dock_on_output("HDMI-A-1", 1) && !cfg.dock_on_output("DP-1", 0));
    }

    #[test]
    fn the_dock_is_on_every_output_until_its_displays_are_narrowed() {
        use crate::outputs::{ScreenChoice, ScreenSet};
        use crate::workflow::DockDisplays;
        let mut cfg = ShellConfig::default();
        assert!(cfg.dock_on_every_output());
        cfg.dock.displays = DockDisplays::Primary;
        assert!(!cfg.dock_on_every_output(), "legacy: the first output only");
        cfg.dock.displays = DockDisplays::All;
        cfg.displays.surfaces.dock = ScreenSet {
            show_on: ScreenChoice::Selected,
            outputs: vec!["DP-1".into()],
        };
        assert!(!cfg.dock_on_every_output());
        cfg.displays.surfaces.dock.outputs.clear();
        assert!(
            cfg.dock_on_every_output(),
            "an empty list allows every output"
        );
        cfg.displays.surfaces.dock.show_on = ScreenChoice::Primary;
        assert!(
            cfg.dock_on_every_output(),
            "no main display set: every output"
        );
        cfg.displays.primary = Some("DP-2".into());
        assert!(!cfg.dock_on_every_output());
    }

    #[test]
    fn launcher_terminal_falls_back_to_the_preferred_one() {
        let mut cfg = ShellConfig::default();
        cfg.apps.terminal = "mandara-test-term".into();
        assert_eq!(cfg.launch_options().terminal, "mandara-test-term");
        // A command of several words is used as written from here on, so its
        // run flag has to be there; a lone program gets its own later.
        for (terminal, expected) in [
            ("term --one \"a b\"", "term --one \"a b\" -e"),
            ("kitty --single-instance -e", "kitty --single-instance -e"),
            ("wezterm start --cwd .", "wezterm start --cwd . --"),
            ("/usr/bin/gnome-terminal --wait", "/usr/bin/gnome-terminal --wait --"),
        ] {
            cfg.apps.terminal = terminal.into();
            assert_eq!(cfg.launch_options().terminal, expected);
        }
        cfg.launcher.launch.terminal = "foot".into();
        assert_eq!(cfg.launch_options().terminal, "foot");
        cfg.launcher.launch.terminal.clear();
        cfg.apps.terminal.clear();
        assert!(
            cfg.launch_options().terminal.is_empty(),
            "unset everywhere: $TERMINAL / detection decide"
        );
    }

    #[test]
    fn app_synonyms_default_on_and_round_trip() {
        assert!(ShellConfig::default().launcher.app_synonyms);
        // Configs written before the setting existed keep the default.
        let old: ShellConfig = toml::from_str("[launcher]\nmax_results = 6\n").unwrap();
        assert!(old.launcher.app_synonyms);
        for on in [false, true] {
            let mut cfg = ShellConfig::default();
            cfg.launcher.app_synonyms = on;
            let text = toml::to_string(&cfg).unwrap();
            assert!(text.contains(&format!("app_synonyms = {on}")), "{text}");
            let back: ShellConfig = toml::from_str(&text).unwrap();
            assert_eq!(back.launcher.app_synonyms, on);
            assert_eq!(back.launcher, cfg.launcher);
        }
        let off: ShellConfig = toml::from_str("[launcher]\napp_synonyms = false\n").unwrap();
        assert!(!off.launcher.app_synonyms);
    }
}

#[cfg(test)]
mod picker_style_tests {
    use super::*;

    /// Every picker layout has a stable name in the config file, and an
    /// existing file without one keeps Slices.
    #[test]
    fn picker_styles_load_by_name() {
        for (name, style) in [("slices", PickerStyle::Slices), ("carousel", PickerStyle::Carousel), ("rays", PickerStyle::Rays), ("arc", PickerStyle::Arc)] {
            let c: WallpaperConfig = toml::from_str(&format!("picker_style = \"{name}\"")).unwrap();
            assert_eq!(c.picker_style, style);
            assert!(toml::to_string(&c).unwrap().contains(&format!("picker_style = \"{name}\"")));
        }
        let c: WallpaperConfig = toml::from_str("").unwrap();
        assert_eq!(c.picker_style, PickerStyle::Slices);
    }
}

#[cfg(test)]
mod desktop_wiring_tests {
    use super::*;
    use crate::desktop::{Corner, CornerAction};
    use crate::workflow::{DOCK_PLUGIN_ID, DockPosition};

    fn with_dock(on: bool) -> ShellConfig {
        let mut c = ShellConfig::default();
        c.plugins.enabled.retain(|p| p != DOCK_PLUGIN_ID);
        c.plugins.disabled.retain(|p| p != DOCK_PLUGIN_ID);
        if on {
            c.plugins.enabled.push(DOCK_PLUGIN_ID.into());
        }
        c
    }

    #[test]
    fn dock_is_opt_in_and_a_disable_wins() {
        assert!(!with_dock(false).dock_enabled());
        let mut c = with_dock(true);
        assert!(c.dock_enabled());
        c.plugins.disabled.push(DOCK_PLUGIN_ID.into());
        assert!(!c.dock_enabled(), "disabled overrides enabled");
    }

    #[test]
    fn the_dock_makes_the_launcher_click_only() {
        let mut c = with_dock(false);
        c.edges.launcher_bottom = true;
        assert!(c.launcher_hover_enabled());
        c.launcher.enabled = false;
        assert!(!c.launcher_hover_enabled(), "no launcher, no edge");
        c.launcher.enabled = true;
        c.edges.launcher_bottom = false;
        assert!(!c.launcher_hover_enabled());
        let mut d = with_dock(true);
        d.edges.launcher_bottom = true;
        assert!(!d.launcher_hover_enabled(), "the dock owns the bottom edge");
        // Turning the dock off brings the user's own choice back.
        assert!(
            with_dock(false).launcher_hover_enabled()
                == ShellConfig::default().edges.launcher_bottom
        );
    }

    #[test]
    fn launcher_keeps_clear_of_a_bottom_dock() {
        assert_eq!(with_dock(false).dock_bottom_clearance(), None);
        let mut c = with_dock(true);
        let expected = c.dock.margin * 2.0 + c.dock.icon_size + c.dock.padding * 2.0;
        assert_eq!(c.dock_bottom_clearance(), Some(expected));
        assert_eq!(
            c.dock.band(),
            c.dock.margin + c.dock.icon_size + c.dock.padding * 2.0
        );
        c.dock.position = DockPosition::Left;
        assert_eq!(
            c.dock_bottom_clearance(),
            None,
            "a side dock leaves the bottom edge free"
        );
    }

    #[test]
    fn active_hot_corners_turn_the_compositors_corner_off() {
        let mut c = ShellConfig::default();
        c.compositor.look.gaps_follow_bar = false;
        assert!(!c.effective_compositor().disable_builtin_hot_corners);
        assert!(matches!(
            c.effective_compositor(),
            std::borrow::Cow::Borrowed(_)
        ));
        c.hot_corners.enabled = true;
        assert!(c.effective_compositor().disable_builtin_hot_corners);
        // Every corner set to nothing: the compositor keeps its own.
        for corner in [
            &mut c.hot_corners.top_left,
            &mut c.hot_corners.top_right,
            &mut c.hot_corners.bottom_left,
            &mut c.hot_corners.bottom_right,
        ] {
            *corner = Corner {
                action: CornerAction::None,
                command: String::new(),
            };
        }
        assert!(!c.effective_compositor().disable_builtin_hot_corners);
        // Gaps that follow the bar still resolve alongside.
        c.hot_corners.top_left.action = CornerAction::Launcher;
        c.compositor.look.gaps_follow_bar = true;
        let eff = c.effective_compositor();
        assert!(eff.disable_builtin_hot_corners);
        assert_eq!(eff.look.gaps_outer, Some(c.bar().side_gap.round() as u32));
    }
}

#[cfg(test)]
mod sidebar_mode_tests {
    use super::*;

    fn parse(sidebar: &str) -> SidebarConfig {
        toml::from_str::<ShellConfig>(&format!("[sidebar]\n{sidebar}"))
            .unwrap()
            .sidebar
    }

    #[test]
    fn old_pinned_flag_still_loads() {
        assert_eq!(parse("pinned = true").mode, SidebarMode::Pinned);
        assert_eq!(parse("pinned = false").mode, SidebarMode::Float);
        assert_eq!(parse("width = 400.0").mode, SidebarMode::Float);
        // An explicit mode wins over a leftover flag.
        assert_eq!(
            parse("pinned = true\nmode = \"push\"").mode,
            SidebarMode::Push
        );
    }

    #[test]
    fn modes_round_trip_and_only_float_never_reserves() {
        for mode in [SidebarMode::Float, SidebarMode::Push, SidebarMode::Pinned] {
            let mut cfg = ShellConfig::default();
            cfg.sidebar.mode = mode;
            let back: ShellConfig = toml::from_str(&toml::to_string(&cfg).unwrap()).unwrap();
            assert_eq!(back.sidebar.mode, mode);
            // Studio edits go through JSON.
            let json: ShellConfig =
                serde_json::from_value(serde_json::to_value(&cfg).unwrap()).unwrap();
            assert_eq!(json.sidebar.mode, mode);
            assert_eq!(mode.reserves_space(), mode != SidebarMode::Float);
        }
    }

    #[test]
    fn pin_button_returns_to_the_previous_mode() {
        let mut s = SidebarConfig {
            mode: SidebarMode::Push,
            ..SidebarConfig::default()
        };
        s.set_pinned(true);
        assert!(s.pinned());
        s.set_pinned(false);
        assert_eq!(s.mode, SidebarMode::Push);
        let mut f = SidebarConfig::default();
        f.set_pinned(true);
        f.set_pinned(false);
        assert_eq!(f.mode, SidebarMode::Float);
        // Unpinning a config that was pinned from Studio (no remembered mode).
        let mut p = SidebarConfig {
            mode: SidebarMode::Pinned,
            unpinned_mode: SidebarMode::Pinned,
            ..SidebarConfig::default()
        };
        p.set_pinned(false);
        assert_eq!(p.mode, SidebarMode::Float);
    }
}

#[cfg(test)]
mod plugin_layout_tests {
    use super::*;

    #[test]
    fn removed_fields_are_backwards_compatible() {
        // A config written before `removed` existed still loads.
        let old: PluginsConfig =
            toml::from_str("enabled = [\"dock\"]\ndisabled = [\"weather\"]\n").unwrap();
        assert!(old.removed.is_empty() && old.removed_places.is_empty());
        // And an empty list stays out of the file.
        let written = toml::to_string(&old).unwrap();
        assert!(!written.contains("removed"), "{written}");
        // Round trip with a removal.
        let mut c = old.clone();
        c.removed.push("weather".into());
        c.removed_places.insert(
            "weather".into(),
            vec![LayoutSlot::new(LayoutLane::BarRight, 0)],
        );
        let back: PluginsConfig = toml::from_str(&toml::to_string(&c).unwrap()).unwrap();
        assert_eq!(back, c);
        assert!(back.is_removed("weather"));
    }

    #[test]
    fn places_come_back_on_the_bar_they_were_taken_from() {
        let mut c = ShellConfig::default();
        let extra = c.bars.next_id();
        c.bars.add(crate::BarConfig::default(), None);
        c.bars
            .get_mut(&extra)
            .expect("the extra bar exists")
            .right
            .push("weather".into());
        let places = c.take_plugin_places("weather");
        assert!(
            places.iter().any(|p| p.bar == extra),
            "the extra bar is remembered: {places:?}"
        );
        c.put_plugin_places("weather", &places);
        assert!(
            c.bars
                .get(&extra)
                .is_some_and(|b| b.right.iter().any(|p| p == "weather")),
            "it comes back where it was"
        );
        // When that bar is gone, the place falls back to the primary.
        let places = c.take_plugin_places("weather");
        c.bars.remove(&extra);
        c.put_plugin_places("weather", &places);
        assert!(
            c.bars
                .bars
                .values()
                .any(|b| b.right.iter().any(|p| p == "weather")),
            "nothing is dropped"
        );
    }

    #[test]
    fn places_are_taken_and_put_back() {
        let mut c = ShellConfig::default();
        let before = c.clone();
        let places = c.take_plugin_places("weather");
        assert_eq!(places, ShellConfig::default_plugin_places("weather"));
        assert!(
            places.iter().any(|s| s.lane == LayoutLane::BarRight)
                && places.iter().any(|s| s.lane == LayoutLane::Sidebar)
        );
        assert!(c.plugin_places("weather").is_empty());
        c.put_plugin_places("weather", &places);
        assert_eq!(c.bar().right, before.bar().right);
        assert_eq!(c.sidebar.tabs, before.sidebar.tabs);
        // Putting back twice never duplicates; indices past the end append.
        c.put_plugin_places("weather", &places);
        assert_eq!(c.bar().right, before.bar().right);
        c.put_plugin_places("x", &[LayoutSlot::new(LayoutLane::BarLeft, usize::MAX)]);
        assert_eq!(c.bar().left.last().map(String::as_str), Some("x"));
    }

    #[test]
    fn prayer_times_is_not_in_the_default_layout() {
        assert!(ShellConfig::default_plugin_places("prayer-times").is_empty());
        let d = PluginsConfig::default();
        assert!(!d.enabled.iter().any(|p| p == "prayer-times"));
    }
}

#[cfg(test)]
mod bar_gap_click_tests {
    use super::*;
    use crate::surfaces::BarRightClick;

    #[test]
    fn the_gaps_stay_the_desktop_unless_chosen() {
        let cfg = ShellConfig::default();
        assert!(!cfg.bar().right_click_gaps);
        assert!(!cfg.bar_gaps_open_menu());
        // A config from before the setting existed keeps today's routing.
        let mut old: ShellConfig =
            toml::from_str("[bar]\nlayout = \"floating-pills\"\nright_click = \"main-menu\"\n")
                .unwrap();
        old.migrate_legacy();
        assert!(!old.bar().right_click_gaps && !old.bar_gaps_open_menu());
        let mut on: ShellConfig =
            toml::from_str("[bar]\nlayout = \"floating-pills\"\nright_click_gaps = true\n")
                .unwrap();
        on.migrate_legacy();
        assert!(on.bar_gaps_open_menu());
    }

    #[test]
    fn only_a_split_bar_has_gaps_to_route() {
        let mut cfg = ShellConfig::default();
        cfg.bar_mut().right_click_gaps = true;
        for layout in BarLayout::ALL {
            cfg.bar_mut().layout = layout;
            assert_eq!(
                cfg.bar_gaps_open_menu(),
                !layout.is_full_width(),
                "{layout:?}"
            );
        }
        // A side bar is always the edge frame: no gaps.
        cfg.bar_mut().layout = BarLayout::FloatingPills;
        for position in [BarPosition::Left, BarPosition::Right] {
            cfg.bar_mut().position = position;
            assert!(!cfg.bar_gaps_open_menu(), "{position:?}");
        }
        cfg.bar_mut().position = BarPosition::Bottom;
        assert!(cfg.bar_gaps_open_menu());
        // Empty bar space that passes clicks through, or opens the desktop's
        // menu itself, leaves the gaps to the desktop too.
        cfg.bar_mut().click_through = true;
        assert!(!cfg.bar_gaps_open_menu());
        cfg.bar_mut().click_through = false;
        cfg.bar_mut().right_click = BarRightClick::DesktopMenu;
        assert!(!cfg.bar_gaps_open_menu());
        cfg.bar_mut().right_click = BarRightClick::Menu;
        assert!(!cfg.bar_gaps_open_menu());
    }
}

#[cfg(test)]
mod desktop_colors_tests {
    use super::*;

    /// #397: on by default, also for a config written before the switch
    /// existed, and an explicit `false` survives a save.
    #[test]
    fn desktop_colors_are_on_by_default_and_old_configs_keep_working() {
        assert!(ShellConfig::default().theme.desktop_colors);
        let old: ShellConfig = toml::from_str("[theme]\nmode = \"light\"\nsync_system = false\n").unwrap();
        assert!(old.theme.desktop_colors && !old.theme.sync_system);
        let none: ShellConfig = toml::from_str("").unwrap();
        assert!(none.theme.desktop_colors);
        let off: ShellConfig = toml::from_str("[theme]\ndesktop_colors = false\n").unwrap();
        assert!(!off.theme.desktop_colors);
        let saved: ShellConfig = toml::from_str(&toml::to_string(&off).unwrap()).unwrap();
        assert!(!saved.theme.desktop_colors);
    }
}

#[cfg(test)]
mod dock_inline_tests {
    use super::*;
    use crate::desktop::AutoHideMode;
    use crate::dock::DockPosition;

    fn eligible_cfg() -> ShellConfig {
        let mut cfg = ShellConfig::default();
        cfg.dock.position = DockPosition::Bottom;
        cfg.dock.share_bar_edge = true;
        let bar = cfg.bar_mut();
        bar.enabled = true;
        bar.position = BarPosition::Bottom;
        bar.layout = BarLayout::FloatingPills;
        bar.auto_hide.mode = AutoHideMode::Never;
        bar.center.clear();
        cfg
    }

    #[test]
    fn share_bar_edge_defaults_false_and_round_trips() {
        assert!(!ShellConfig::default().dock.share_bar_edge);
        let old: ShellConfig = toml::from_str("[dock]\nicon_size = 48.0\n").unwrap();
        assert!(!old.dock.share_bar_edge);
        let on = eligible_cfg();
        let saved: ShellConfig = toml::from_str(&toml::to_string(&on).unwrap()).unwrap();
        assert!(saved.dock.share_bar_edge);
    }

    #[test]
    fn two_bars_on_the_same_display_leave_the_dock_no_room() {
        use crate::outputs::{ScreenChoice, ScreenSet};
        let only = |name: &str| ScreenSet { show_on: ScreenChoice::Selected, outputs: vec![name.into()] };
        let mut cfg = eligible_cfg();
        cfg.bar_mut().displays = only("DP-1");
        let pills = cfg.bar().clone();
        let second = cfg.bars.add(pills, None).unwrap();
        cfg.bars.get_mut(&second).unwrap().displays = only("DP-1");
        assert_eq!(cfg.dock_inline_blocker(None), Some(DockInlineBlocker::AnotherBottomBar));
        // Each on a display of its own: there is room on both.
        cfg.bars.get_mut(&second).unwrap().displays = only("DP-2");
        for monitor in [None, Some("DP-1"), Some("DP-2")] {
            assert_eq!(cfg.dock_inline_blocker(monitor), None, "{monitor:?}");
        }
        assert_eq!(cfg.dock_inline_blocker(Some("DP-3")), Some(DockInlineBlocker::NoBottomFloatingPillsBar));
    }

    #[test]
    fn dock_inline_blocker_checks_every_requirement() {
        let cfg = eligible_cfg();
        assert_eq!(cfg.dock_inline_blocker(None), None);
        assert!(cfg.dock_can_share_bar_edge(None));

        let mut off = cfg.clone();
        off.dock.share_bar_edge = false;
        assert!(!off.dock_can_share_bar_edge(None));

        let mut side = cfg.clone();
        side.dock.position = DockPosition::Left;
        assert_eq!(
            side.dock_inline_blocker(None),
            Some(DockInlineBlocker::DockNotBottom)
        );

        let mut top_bar = cfg.clone();
        top_bar.bar_mut().position = BarPosition::Top;
        assert_eq!(
            top_bar.dock_inline_blocker(None),
            Some(DockInlineBlocker::NoBottomFloatingPillsBar)
        );

        let mut full_bar = cfg.clone();
        full_bar.bar_mut().layout = BarLayout::MinimalEdge;
        assert_eq!(
            full_bar.dock_inline_blocker(None),
            Some(DockInlineBlocker::NoBottomFloatingPillsBar)
        );

        let mut hiding = cfg.clone();
        hiding.bar_mut().auto_hide.mode = AutoHideMode::Overlap;
        assert_eq!(
            hiding.dock_inline_blocker(None),
            Some(DockInlineBlocker::BarAutoHides)
        );

        let mut busy = cfg.clone();
        busy.bar_mut().center.push("clock".into());
        assert_eq!(
            busy.dock_inline_blocker(None),
            Some(DockInlineBlocker::CenterNotEmpty)
        );
    }

    #[test]
    fn bar_pill_rows_defaults_single_and_round_trips() {
        assert_eq!(BarConfig::default().pill_rows, BarPillRows::Single);
        for mode in BarPillRows::ALL {
            let mut cfg = ShellConfig::default();
            cfg.bar_mut().pill_rows = mode;
            let saved: ShellConfig = toml::from_str(&toml::to_string(&cfg).unwrap()).unwrap();
            assert_eq!(saved.bar().pill_rows, mode);
        }
    }

    #[test]
    fn a_bar_joined_by_side_bars_has_no_room_for_the_dock() {
        let mut cfg = eligible_cfg();
        cfg.side_bars.enabled = true;
        cfg.side_bars.joined = true;
        cfg.side_bars.left.enabled = true;
        for monitor in [None, Some("DP-1")] {
            assert_eq!(cfg.dock_inline_blocker(monitor), Some(DockInlineBlocker::BarJoined), "{monitor:?}");
        }
        // Side by side with it, they leave its pills alone.
        cfg.side_bars.joined = false;
        for monitor in [None, Some("DP-1")] {
            assert_eq!(cfg.dock_inline_blocker(monitor), None, "{monitor:?}");
        }
    }

    #[test]
    fn a_second_bottom_bar_can_hold_the_dock_where_it_reaches_the_edge() {
        let mut cfg = eligible_cfg();
        let pills = cfg.bar().clone();
        // The main bar goes to the top: the second one reaches the edge.
        cfg.bar_mut().position = BarPosition::Top;
        let second = cfg.bars.add(pills, None).unwrap();
        assert_eq!(cfg.bottom_edge_bar("DP-1").unwrap().0, second);
        assert_eq!(cfg.dock_inline_blocker(Some("DP-1")), None);
        assert_eq!(cfg.dock_inline_blocker(None), None);
        // Both at the bottom: the main bar is the one at the edge.
        cfg.bar_mut().position = BarPosition::Bottom;
        cfg.bar_mut().layout = BarLayout::MinimalEdge;
        assert_ne!(cfg.bottom_edge_bar("DP-1").unwrap().0, second);
        assert_eq!(
            cfg.dock_inline_blocker(Some("DP-1")),
            Some(DockInlineBlocker::NoBottomFloatingPillsBar)
        );
        assert_eq!(
            cfg.dock_inline_blocker(None),
            Some(DockInlineBlocker::NoBottomFloatingPillsBar)
        );
        // Glass pills too: the other bar stands where the dock would reach.
        cfg.bar_mut().layout = BarLayout::FloatingPills;
        for monitor in [None, Some("DP-1")] {
            assert_eq!(cfg.dock_inline_blocker(monitor), Some(DockInlineBlocker::AnotherBottomBar), "{monitor:?}");
        }
        // The main bar on DP-1 alone: the others have the second one.
        cfg.bar_mut().monitors = "DP-1".into();
        assert_eq!(cfg.dock_inline_blocker(Some("HDMI-A-1")), None);
        assert_eq!(cfg.dock_inline_blocker(None), None);
    }
}
