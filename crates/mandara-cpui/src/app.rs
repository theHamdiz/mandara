//! CPUI `App` implementations for the shell surfaces.
//!
//! State is owned here, not in GPUI entities: an mpsc receiver from the backend
//! marks the app dirty and the next frame reads the new values.

use std::time::{Duration, Instant};

use cpui::{App, Rect as CpuiRect, Ui};
use mandara_config::ShellConfig;
use mandara_i18n::{language, t};

use crate::{plugins::PluginRegistry, spring::Spring, surface::Rect};

/// Usual spacing between compact bar controls.
const BAR_GAP_PX: f32 = 8.0;
/// Extra spacing reached by the Phase 0 spring demonstration.
const PULSE_GAP_PX: f32 = 12.0;
/// How long an OSD stays mapped after its most recent update.
pub const OSD_HOLD: Duration = Duration::from_millis(1_800);

#[derive(Copy, Clone, Debug, PartialEq, Eq)]
enum OsdKind {
    Volume,
    Brightness,
}

/// A compact, non-interactive on-screen display.
///
/// It deliberately owns only presentation state. The audio and backlight
/// services remain the source of truth and can send a new value whenever they
/// change; no OSD surface needs to stay alive while nothing is happening.
#[derive(Debug, Clone)]
pub struct OsdApp {
    kind: OsdKind,
    percent: u8,
    muted: bool,
    visible_until: Instant,
    dirty: bool,
}

/// The first CPUI launcher view. Surface ownership stays in the Wayland host;
/// this model is deliberately independent so a top-bar activation can open it
/// without involving the old GPUI command registry.
#[derive(Default)]
pub struct LauncherApp {
    pub query: String,
    selected: Option<String>,
    /// Whether CPUI gave the query field keyboard focus on the last frame.
    query_focused: bool,
    /// Query bounds in launcher-surface logical pixels, for the IME caret.
    query_rect: Option<Rect>,
}

const LAUNCHER_APPS: [&str; 3] = ["Terminal", "Files", "Settings"];

/// Visibility state owned by the shell coordinator, rather than by a CPUI
/// frame. This lets the launcher chip be both its open and close affordance.
#[derive(Debug, Default)]
pub struct LauncherVisibility {
    open: bool,
}

impl LauncherVisibility {
    /// Toggles the launcher and returns its new visibility.
    pub fn toggle(&mut self) -> bool {
        self.open = !self.open;
        self.open
    }

    /// Closes after an activated result leaves the launcher UI.
    pub fn close(&mut self) {
        self.open = false;
    }
}

impl LauncherApp {
    /// The fixed bootstrap catalog, narrowed by the current query. A later
    /// catalog/provider bridge can replace this without changing UI state.
    fn matching_apps(&self) -> impl Iterator<Item = &'static str> + '_ {
        let query = self.query.to_lowercase();
        LAUNCHER_APPS
            .into_iter()
            .filter(move |app| app.to_lowercase().contains(&query))
    }

    /// Records an activation only for a currently visible result.
    fn activate(&mut self, app: &str) -> bool {
        if self.matching_apps().any(|candidate| candidate == app) {
            self.selected = Some(app.to_owned());
            true
        } else {
            false
        }
    }

    /// Consumes the next selected result so a host can close the layer before
    /// forwarding the action to its future application-command broker.
    pub fn take_activation(&mut self) -> Option<String> {
        self.selected.take()
    }

    /// Whether the query field owns keyboard focus this frame. Text-input-v3
    /// events are only routed here while this is true.
    pub fn query_focused(&self) -> bool {
        self.query_focused
    }

    /// The focused query's bounds, used to place the IME candidate window.
    pub fn query_rect(&self) -> Option<Rect> {
        self.query_rect
    }
}

impl App for LauncherApp {
    fn ui(&mut self, ui: &mut Ui<'_>) {
        let apps = self.matching_apps().collect::<Vec<_>>();
        let mut query_focused = false;
        let mut query_rect = None;
        ui.card().children(|ui| {
            ui.heading(t("Launcher"));
            let response = ui
                .text_input(&mut self.query)
                .placeholder(t("Search"))
                .autofocus()
                .response();
            query_focused = response.focused();
            query_rect = input_rect(response.rect());
            for app in apps {
                let response = ui.button(app).response();
                if response.clicked() {
                    self.activate(app);
                }
            }
        });
        self.query_focused = query_focused;
        self.query_rect = query_rect;
    }
}

impl OsdApp {
    /// Starts (or refreshes) a volume OSD. Values above 100 are supported for
    /// PipeWire's boosted-volume range but the visual track remains bounded.
    pub fn volume(percent: f32, muted: bool, now: Instant) -> Self {
        Self {
            kind: OsdKind::Volume,
            percent: percent.clamp(0.0, 150.0).round() as u8,
            muted,
            visible_until: now + OSD_HOLD,
            dirty: true,
        }
    }

    /// Reuses a mapped OSD for a new service event and restarts its hold time.
    pub fn set_volume(&mut self, percent: f32, muted: bool, now: Instant) {
        self.percent = percent.clamp(0.0, 150.0).round() as u8;
        self.muted = muted;
        self.kind = OsdKind::Volume;
        self.visible_until = now + OSD_HOLD;
        self.dirty = true;
    }

    /// Starts a hardware-brightness OSD. Backlights are never boosted, so the
    /// UI and progress track both stay within 0 through 100 percent.
    pub fn brightness(percent: f32, now: Instant) -> Self {
        Self {
            kind: OsdKind::Brightness,
            percent: percent.clamp(0.0, 100.0).round() as u8,
            muted: false,
            visible_until: now + OSD_HOLD,
            dirty: true,
        }
    }

    /// Reuses a mapped OSD for a hardware brightness update.
    pub fn set_brightness(&mut self, percent: f32, now: Instant) {
        self.kind = OsdKind::Brightness;
        self.percent = percent.clamp(0.0, 100.0).round() as u8;
        self.muted = false;
        self.visible_until = now + OSD_HOLD;
        self.dirty = true;
    }

    /// Whether the host should keep this transient layer surface mapped.
    pub fn visible_at(&self, now: Instant) -> bool {
        now < self.visible_until
    }

    /// Duration until the next lifecycle decision, never negative.
    pub fn remaining(&self, now: Instant) -> Duration {
        self.visible_until.saturating_duration_since(now)
    }

    /// Whether a new service value requires an immediate CPUI frame.
    pub fn needs_redraw(&self) -> bool {
        self.dirty
    }

    /// Marks the current value as presented after its CPUI snapshot commits.
    pub fn mark_presented(&mut self) {
        self.dirty = false;
    }
}

impl App for OsdApp {
    fn ui(&mut self, ui: &mut Ui<'_>) {
        ui.card().children(|ui| {
            ui.heading(t(match self.kind {
                OsdKind::Volume => "Volume",
                OsdKind::Brightness => "Brightness",
            }));
            let label = if self.kind == OsdKind::Volume && self.muted {
                t("Muted").to_owned()
            } else {
                format!("{}%", self.percent)
            };
            ui.text(label);
            ui.progress(f64::from(self.percent) / 100.0);
        });
    }
}

/// The Milestone 1 bar: workspace numbers, window title, clock and a text field
/// used to exercise the Fcitx5 bridge end to end.
#[derive(Default)]
pub struct BarApp {
    pub workspaces: String,
    pub title: String,
    pub clock: String,
    pub query: String,
    /// Enabled plugin ids in display order. Their CPUI views arrive one at a
    /// time; keeping the layout state here means they will not need a GPUI
    /// registry bridge when they do.
    pub plugins: Vec<String>,
    /// The most recently activated top-bar chip. This is the CPUI-side action
    /// seam; the plugin-command broker will consume it in the next slice.
    pub active_plugin: Option<String>,
    /// Spring-driven extra space after the exercise control.
    pub pulse: Spring,
    pulse_on: bool,
    input_regions: Vec<Rect>,
    pub dirty: bool,
}

impl BarApp {
    /// Replaces the pending bar layout from a config snapshot.
    pub fn apply_plugin_config(&mut self, config: &ShellConfig) {
        let registry = PluginRegistry::from_config(config);
        let plugins = [&config.bar.left, &config.bar.center, &config.bar.right]
            .into_iter()
            .flat_map(|lane| registry.enabled_bar_items(lane))
            .map(|plugin| plugin.id.clone())
            .collect();
        if self.plugins != plugins {
            self.plugins = plugins;
            self.dirty = true;
        }
    }

    /// Advances the small surface-local spring and marks the next CPUI frame
    /// dirty only while it has visible motion left.
    pub fn advance_animation(&mut self, elapsed_s: f32) -> bool {
        let animating = self.pulse.advance(elapsed_s);
        self.dirty |= animating;
        animating
    }

    /// Whether the host should request another animation frame.
    pub fn is_animating(&self) -> bool {
        self.pulse.is_animating()
    }

    /// Interactive bounds from CPUI's previous layout pass. The host makes
    /// transparent bar pixels click through outside these controls.
    pub fn input_regions(&self) -> &[Rect] {
        &self.input_regions
    }

    /// Consumes one chip activation for the shell-surface coordinator.
    pub fn take_active_plugin(&mut self) -> Option<String> {
        self.active_plugin.take()
    }

    fn toggle_pulse(&mut self) {
        self.pulse_on = !self.pulse_on;
        self.pulse
            .set_target(if self.pulse_on { PULSE_GAP_PX } else { 0.0 });
        self.dirty = true;
    }
}

fn input_rect(rect: CpuiRect) -> Option<Rect> {
    if ![rect.x, rect.y, rect.w, rect.h]
        .into_iter()
        .all(f32::is_finite)
    {
        return None;
    }
    let x0 = rect.x.floor();
    let y0 = rect.y.floor();
    let x1 = rect.right().ceil();
    let y1 = rect.bottom().ceil();
    let width = x1 - x0;
    let height = y1 - y0;
    (width > 0.0 && height > 0.0).then_some(Rect {
        x: x0 as i32,
        y: y0 as i32,
        width: width as i32,
        height: height as i32,
    })
}

impl App for BarApp {
    fn ui(&mut self, ui: &mut Ui<'_>) {
        let mut clicked = false;
        let mut activated_plugin = None;
        let mut input_regions = Vec::new();
        ui.row()
            .gap(BAR_GAP_PX + self.pulse.value())
            .children(|ui| {
                // `Lang::sample` is Arabic under an Arabic config, exercising
                // CPUI shaping with the same language selection as the shell.
                ui.text(language().sample());
                let refresh = ui.button(t("Refresh")).response();
                if refresh.clicked() {
                    clicked = true;
                }
                if let Some(rect) = input_rect(refresh.rect()) {
                    input_regions.push(rect);
                }
                for plugin in &self.plugins {
                    let chip = ui.button(plugin).response();
                    if chip.clicked() {
                        activated_plugin = Some(plugin.clone());
                    }
                    if let Some(rect) = input_rect(chip.rect()) {
                        input_regions.push(rect);
                    }
                }
                ui.text(&self.workspaces);
                ui.text(&self.title);
                ui.text(&self.clock);
                let search = ui
                    .text_input(&mut self.query)
                    .placeholder(t("Search"))
                    .response();
                if let Some(rect) = input_rect(search.rect()) {
                    input_regions.push(rect);
                }
            });
        self.input_regions = input_regions;
        let interaction_changed = clicked || activated_plugin.is_some();
        if clicked {
            self.toggle_pulse();
        }
        if let Some(plugin) = activated_plugin {
            self.title = format!("{plugin} selected");
            self.active_plugin = Some(plugin);
            self.dirty = true;
        }
        // The frame is now current; a backend event will set `dirty` again.
        self.dirty &= interaction_changed;
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use cpui::{Context, Offscreen, Theme};
    use mandara_i18n::Lang;

    use crate::fonts::font_set;

    #[test]
    fn a_new_bar_starts_clean() {
        let app = BarApp::default();
        assert!(!app.dirty);
    }

    #[test]
    fn config_populates_enabled_plugins_in_lane_order() {
        let mut config = ShellConfig::default();
        config.plugins.disabled.push("weather".into());
        let mut app = BarApp::default();

        app.apply_plugin_config(&config);

        assert!(app.dirty);
        assert_eq!(app.plugins.first().map(String::as_str), Some("launcher"));
        assert!(app.plugins.iter().all(|id| id != "weather"));
        assert_eq!(app.plugins.iter().position(|id| id == "clock"), Some(3));
    }

    #[test]
    fn pulse_requests_frames_until_it_settles() {
        let mut app = BarApp::default();
        app.toggle_pulse();
        assert!(app.is_animating());
        for _ in 0..60 {
            app.advance_animation(1.0 / 60.0);
        }
        assert!(!app.is_animating());
        assert!(app.pulse.value() > 0.0);
    }

    #[test]
    fn offscreen_frame_draws_the_arabic_bar_without_a_window() {
        let prior = language();
        mandara_i18n::set_language(Lang::Ar);
        let fonts = font_set();
        let mut target = Offscreen::with_fonts(320.0, 32.0, 1.0, &fonts).expect("offscreen target");
        let mut context = Context::new(Theme::dark());
        let mut app = BarApp::default();

        context.frame(&mut target, &mut app);
        let output = context.frame(&mut target, &mut app);

        mandara_i18n::set_language(prior);
        assert!(output.drawn);
        assert!(target.snapshot().pixels.iter().any(|pixel| {
            let [blue, green, red, alpha] = pixel.to_le_bytes();
            alpha == u8::MAX && u16::from(red) + u16::from(green) + u16::from(blue) > 540
        }));
    }

    #[test]
    fn launcher_search_filters_the_bootstrap_catalog_case_insensitively() {
        let mut app = LauncherApp {
            query: "FiLe".into(),
            ..Default::default()
        };

        assert_eq!(app.matching_apps().collect::<Vec<_>>(), ["Files"]);

        app.query = "".into();
        assert_eq!(app.matching_apps().collect::<Vec<_>>(), LAUNCHER_APPS);
    }

    #[test]
    fn launcher_activation_is_visible_only_and_consumed_once() {
        let mut app = LauncherApp {
            query: "term".into(),
            ..Default::default()
        };

        assert!(app.activate("Terminal"));
        assert_eq!(app.take_activation().as_deref(), Some("Terminal"));
        assert_eq!(app.take_activation(), None);
        assert!(!app.activate("Files"));
    }

    #[test]
    fn launcher_query_takes_focus_and_reports_an_ime_target() {
        let fonts = font_set();
        let mut target =
            Offscreen::with_fonts(640.0, 420.0, 1.0, &fonts).expect("launcher offscreen target");
        let mut context = Context::new(Theme::dark());
        let mut app = LauncherApp::default();

        context.frame(&mut target, &mut app);
        let output = context.frame(&mut target, &mut app);

        assert!(app.query_focused());
        assert!(app.query_rect().is_some());
        assert!(output.ime);
        assert!(app.query.is_empty());
    }

    #[test]
    fn launcher_query_loses_ime_focus_when_pressed_elsewhere() {
        let fonts = font_set();
        let mut target =
            Offscreen::with_fonts(640.0, 420.0, 1.0, &fonts).expect("launcher offscreen target");
        let mut context = Context::new(Theme::dark());
        let mut app = LauncherApp::default();

        context.frame(&mut target, &mut app);
        context.frame(&mut target, &mut app);
        assert!(app.query_focused());

        context.input.pointer = Some((620.0, 400.0));
        context.input.pressed = true;
        context.frame(&mut target, &mut app);
        context.input.pressed = false;
        let output = context.frame(&mut target, &mut app);

        assert!(!app.query_focused());
        assert!(!output.ime);
    }

    #[test]
    fn launcher_visibility_toggles_and_closes_after_activation() {
        let mut visibility = LauncherVisibility::default();

        assert!(visibility.toggle());
        assert!(!visibility.toggle());
        assert!(visibility.toggle());
        visibility.close();
        assert!(visibility.toggle());
    }

    #[test]
    fn interactive_widgets_produce_input_regions_after_layout() {
        let mut target = Offscreen::new(320.0, 32.0, 1.0).expect("offscreen target");
        let mut context = Context::new(Theme::dark());
        let mut app = BarApp::default();

        context.frame(&mut target, &mut app);
        context.frame(&mut target, &mut app);

        assert_eq!(app.input_regions().len(), 2);
        assert!(
            app.input_regions()
                .iter()
                .all(|region| region.width > 0 && region.height > 0)
        );
    }

    #[test]
    fn configured_plugin_chips_are_clickable_top_bar_controls() {
        let mut target = Offscreen::new(1_920.0, 32.0, 1.0).expect("offscreen target");
        let mut context = Context::new(Theme::dark());
        let mut app = BarApp::default();
        app.apply_plugin_config(&ShellConfig::default());

        context.frame(&mut target, &mut app);
        context.frame(&mut target, &mut app);
        // Refresh + text input + every configured plugin have a hit region.
        assert_eq!(app.input_regions().len(), app.plugins.len() + 2);
        let chip = app.input_regions()[1];
        context.input.pointer = Some((
            (chip.x + chip.width / 2) as f32,
            (chip.y + chip.height / 2) as f32,
        ));
        context.input.pressed = true;
        context.frame(&mut target, &mut app);
        context.input.released = true;
        context.frame(&mut target, &mut app);

        assert_eq!(
            app.active_plugin.as_deref(),
            app.plugins.first().map(String::as_str)
        );
    }

    #[test]
    fn refresh_click_starts_the_spring() {
        let mut target = Offscreen::new(320.0, 32.0, 1.0).expect("offscreen target");
        let mut context = Context::new(Theme::dark());
        let mut app = BarApp::default();

        context.frame(&mut target, &mut app);
        let refresh = app.input_regions()[0];
        context.input.pointer = Some((
            (refresh.x + refresh.width / 2) as f32,
            (refresh.y + refresh.height / 2) as f32,
        ));
        context.input.pressed = true;
        context.frame(&mut target, &mut app);
        context.input.released = true;
        context.frame(&mut target, &mut app);

        assert!(app.is_animating());
    }

    #[test]
    fn volume_osd_clamps_boost_and_expires_after_its_hold() {
        let now = Instant::now();
        let mut app = OsdApp::volume(180.0, false, now);

        assert_eq!(app.percent, 150);
        assert!(app.visible_at(now + OSD_HOLD - Duration::from_millis(1)));
        assert!(!app.visible_at(now + OSD_HOLD));

        app.set_volume(-2.0, true, now);
        assert_eq!(app.percent, 0);
        assert!(app.muted);
    }

    #[test]
    fn brightness_osd_stays_in_its_hardware_range_and_replaces_volume() {
        let now = Instant::now();
        let mut app = OsdApp::volume(130.0, true, now);
        app.set_brightness(120.0, now);

        assert_eq!(app.kind, OsdKind::Brightness);
        assert_eq!(app.percent, 100);
        assert!(!app.muted);
    }

    #[test]
    fn volume_osd_draws_offscreen_without_a_window() {
        let mut target = Offscreen::new(320.0, 112.0, 1.0).expect("offscreen target");
        let mut context = Context::new(Theme::dark());
        let mut app = OsdApp::volume(42.0, false, Instant::now());

        context.frame(&mut target, &mut app);
        let output = context.frame(&mut target, &mut app);

        assert!(output.drawn);
        assert!(
            target
                .snapshot()
                .pixels
                .iter()
                .any(|pixel| pixel >> 24 == u32::from(u8::MAX))
        );
    }
}
