//! Studio → Displays: arrangement canvas (drag to place, edges snap),
//! per-output mode / refresh / scale / rotation / VRR / on-off, "apply with
//! revert countdown", saved profiles (auto-applied on hotplug by the shell),
//! persistence to the compositor drop-ins, which displays show the bar /
//! OSD / notifications / wallpaper, external-monitor brightness over DDC/CI,
//! and the night light.
//!
//! Display changes go through `wlr-output-management` from this process
//! (the countdown thread lives here too); night-light state is the
//! shell's, read with `mandara msg nightlight status`.

use mandara_ui::bidi::Bidi as _;
use std::collections::{BTreeSet, HashMap};
use std::sync::Arc;
use std::time::{Duration, Instant};

use gpui::{
    AnyElement, ClickEvent, Context, FontWeight, Global, InteractiveElement, IntoElement,
    MouseButton, MouseDownEvent, MouseMoveEvent, MouseUpEvent, ParentElement, SharedString,
    StatefulInteractiveElement, Styled, Window, div, prelude::FluentBuilder as _, px,
};
use mandara_compositor::ClientInfo;
use mandara_config::ShellConfig;
use mandara_config::compositor::Target;
use mandara_config::outputs::{
    DisplayProfile, NightSchedule, OutputConfig, ScreenChoice, SurfaceKind, Transform, VrrMode,
    user_output_rules,
};
use mandara_core::ToGpui;
use mandara_i18n::{t, tf, tk, tr};
use mandara_services::gamma::GammaSupport;
use mandara_services::{ddc, outputs::{self, TestState}};
use mandara_theme::MandaraPalette;
use mandara_ui::icons::icon;
use mandara_ui::plugins::{displays, lifecycle::is_on};
use mandara_ui::state::update_config;

use super::StudioView;
use super::compositor_page::{badge, button, card, chip, heading, tip};
use super::ddc_writes::{DdcWrites, WRITE_DEADLINE};
use super::launcher_page::page_section;
use super::themes_page::section_head;
use crate::registry::{self, Section};
use crate::tokens::*;
use mandara_ui::style::ClipRounded as _;

// ── Page constants ──────────────────────────────────────────────────────────

/// Arrangement canvas height and the padding around the monitors in it.
const CANVAS_H_PX: f32 = 240.0;
const CANVAS_PAD_PX: f32 = 28.0;
/// Edges closer than this (logical px) snap together while dragging.
const SNAP_LOGICAL_PX: f32 = 48.0;
/// Fallback logical size of an output with no known mode.
const FALLBACK_W: f32 = 1920.0;
const FALLBACK_H: f32 = 1080.0;
/// Scales offered as chips (the current one is added when different).
const SCALES: &[f32] = &[1.0, 1.25, 1.5, 1.75, 2.0];
/// Resolutions and refresh rates shown before the list is cut.
const MAX_RESOLUTIONS: usize = 8;
const MAX_RATES: usize = 6;
/// Scales closer than this are the same chip.
const SCALE_EPSILON: f32 = 0.005;
/// Re-read outputs this often while the page shows (hotplug, other tools).
const HEADS_REFRESH: Duration = Duration::from_secs(10);
/// Re-read them this often while a change is being undone.
const UNDO_REFRESH: Duration = Duration::from_secs(1);
/// Night-light status refresh.
const NIGHT_REFRESH: Duration = Duration::from_secs(5);
/// Page tick (countdown text, refreshes).
const TICK: Duration = Duration::from_millis(500);
/// Millihertz per hertz.
const MHZ_PER_HZ: f32 = 1000.0;
/// Percent per whole.
const PERCENT: f32 = 100.0;
/// Preview length of the night temperature, seconds.
const PREVIEW_SECONDS: &str = "4";

/// The Displays registry groups drawn in each page section (folds); the
/// night light's rows go by path. A unit test checks that every row of the
/// section is drawn somewhere.
const ARRANGEMENT_GROUP: &str = tk("Arrangement");
const BRIGHTNESS_GROUP: &str = tk("External brightness");
const SOFT_BRIGHTNESS_GROUP: &str = tk("Software dimming");
const PROFILE_GROUPS: &[&str] = &[ARRANGEMENT_GROUP];
const BRIGHTNESS_GROUPS: &[&str] = &[BRIGHTNESS_GROUP, SOFT_BRIGHTNESS_GROUP];

/// Display picker under the canvas: equal cards, one per connected display.
const MONITOR_GRID: CardGrid = CardGrid {
    min_w: 190.0,
    max_w: 300.0,
    gap: SPACE_10_PX,
};
/// Every display card's height (one line of name, one of mode).
const MONITOR_CARD_H_PX: f32 = DIM_60_PX;
/// Profile cards: equal width and height whatever their names.
const PROFILE_GRID: CardGrid = CardGrid {
    // The longest *Apply* of any language beside the round buttons.
    min_w: 332.0,
    max_w: 512.0,
    gap: SPACE_12_PX,
};
const PROFILE_PAD_PX: f32 = SPACE_14_PX;
const PROFILE_GAP_PX: f32 = SPACE_10_PX;
/// A profile card: its padding and ring, the title row, one line of
/// displays and the action row, each a fixed height.
const PROFILE_CARD_H_PX: f32 = 2.0 * (PROFILE_PAD_PX + BORDER_2_PX)
    + DIM_36_PX
    + PROFILE_GAP_PX
    + LEADING_16_PX
    + PROFILE_GAP_PX
    + DIM_34_PX;
/// The profile name field's key.
const PROFILE_NAME_FIELD: &str = "display-profile-name";
const DISPLAYS_GATE: super::plugin_gate::Gate = super::plugin_gate::Gate {
    will: &[
        tk("Lets you arrange your screens and set resolution, scale and rotation, with an automatic undo"),
        tk("Saves arrangements as profiles and applies them when the same monitors connect"),
        tk("Shows and sets the brightness of external monitors"),
    ],
    wont: &[tk("Change your screens when you switch it off")],
};

/// The label column of the selected display's rows.
const OUTPUT_LABEL_W_PX: f32 = DIM_140_PX;

/// A tested change that is neither kept nor undone.
#[derive(Copy, Clone, Debug, PartialEq)]
enum Testing {
    /// It is undone at this instant unless kept.
    Until(Instant),
    /// Time is up: undoing it may take a few attempts.
    Reverting,
    /// It couldn't be undone. Reverting tries again.
    Failed,
}

#[derive(Default)]
struct DisplaysStudio {
    heads: Option<Result<Vec<outputs::Head>, String>>,
    /// Shell placement also works when the compositor owns mode settings.
    output_names: Vec<String>,
    heads_at: Option<Instant>,
    /// Edited arrangement (one entry per head, same order).
    draft: Vec<OutputConfig>,
    baseline: Vec<OutputConfig>,
    generation: u64,
    selected: usize,
    /// Dragging output `index` from pointer `start` (window px) and its
    /// logical position then.
    drag: Option<(usize, gpui::Point<gpui::Pixels>, (i32, i32))>,
    busy: bool,
    message: Option<(String, bool)>,
    testing: Option<Testing>,
    support: Option<GammaSupport>,
    night: Option<serde_json::Value>,
    night_at: Option<Instant>,
    ddc: Option<(ddc::Access, Vec<ddc::DdcMonitor>)>,
    /// Grows each time the Displays plugin is switched off: monitors asked
    /// before then are dropped when they answer.
    ddc_epoch: u64,
    ddc_wants: Arc<DdcWrites>,
    ddc_shown: HashMap<String, u32>,
    clients: Option<Vec<String>>,
    user_rules: Option<BTreeSet<String>>,
    /// The `id` of the profile being tested; kept, it is the one used last.
    trying: Option<String>,
    /// The `id` of the profile whose name is being edited.
    naming: Option<String>,
    /// Its name field just opened: it takes the keyboard.
    type_name: bool,
    /// The page loop runs.
    alive: bool,
}
impl DisplaysStudio {
    fn begin_change(&mut self) {
        self.generation = self.generation.wrapping_add(1);
        self.busy = true;
    }
    fn finish_change(&mut self) {
        self.generation = self.generation.wrapping_add(1);
        self.busy = false;
    }
    fn accepts(&self, generation: u64) -> bool {
        !self.busy && self.drag.is_none() && self.generation == generation
    }
    fn refresh_draft(&mut self, fresh: Vec<OutputConfig>) {
        let same_set = self
            .draft
            .iter()
            .map(|c| &c.name)
            .eq(fresh.iter().map(|c| &c.name));
        if !same_set || self.draft == self.baseline || self.draft == fresh {
            self.baseline = fresh.clone();
            self.draft = fresh;
        }
    }
    /// What the page keeps once the Displays plugin is off: what the shell's
    /// placement, the night light and a change being tested need. The
    /// arrangement, its draft and the monitors' brightness go, and answers
    /// asked for before are dropped when they arrive.
    fn released(self) -> Self {
        Self {
            output_names: self.output_names,
            generation: self.generation.wrapping_add(1),
            busy: self.busy,
            testing: self.testing,
            trying: self.trying,
            support: self.support,
            night: self.night,
            night_at: self.night_at,
            clients: self.clients,
            ddc_epoch: self.ddc_epoch.wrapping_add(1),
            alive: self.alive,
            ..Default::default()
        }
    }
    /// The page was left: probes start fresh on the next visit, and how the
    /// last change went is old news by then.
    fn left(&mut self) {
        self.alive = false;
        self.message = None;
        self.ddc = None;
        self.clients = None;
        self.user_rules = None;
    }
    fn applied(&mut self, submitted: Vec<OutputConfig>, seconds: u32) {
        self.baseline = submitted;
        self.testing = Some(Testing::Until(Instant::now() + Duration::from_secs(seconds.into())));
    }
    /// Time is up. Whether the change is undone is asked, not assumed.
    fn tick(&mut self, now: Instant) {
        if matches!(self.testing, Some(Testing::Until(at)) if now >= at) {
            self.testing = Some(Testing::Reverting);
            self.generation = self.generation.wrapping_add(1);
            self.heads_at = None;
        }
    }
    fn heads_due(&self, now: Instant) -> bool {
        let every = if self.testing == Some(Testing::Reverting) { UNDO_REFRESH } else { HEADS_REFRESH };
        self.heads_at.is_none_or(|at| now.saturating_duration_since(at) >= every)
    }
    /// How the change stands, by the one who undoes it.
    fn heard(&mut self, state: TestState, remaining: Option<Duration>) {
        let was = self.testing.take();
        self.testing = match state {
            TestState::Counting => Some(Testing::Until(Instant::now() + remaining.unwrap_or_default())),
            TestState::Reverting => Some(Testing::Reverting),
            TestState::Failed => Some(Testing::Failed),
            TestState::Idle | TestState::Reverted => None,
        };
        // It ended without being kept here: another test isn't about it.
        if self.testing.is_none() {
            self.trying = None;
        }
        if was.is_some() && state == TestState::Reverted {
            self.message = Some((t("Reverted to the previous arrangement").into(), false));
        }
    }
    /// Someone kept the change.
    fn kept(&mut self, result: Result<bool, String>) {
        self.finish_change();
        self.heads_at = None;
        match result {
            Ok(true) => {
                self.testing = None;
                self.message = Some((t("Kept").into(), false));
            }
            // Too late: it is being undone.
            Ok(false) => self.testing = Some(Testing::Reverting),
            Err(error) => self.message = Some((error, true)),
        }
    }
    /// Someone settled for what is on the screens.
    fn dismissed(&mut self, result: Result<(), String>) {
        self.finish_change();
        self.heads_at = None;
        match result {
            Ok(()) => (self.testing, self.trying, self.message) = (None, None, None),
            Err(error) => self.message = Some((error, true)),
        }
    }
    /// Someone undid it, or tried to; `was` before that.
    fn reverted(&mut self, result: Result<bool, String>, was: Option<Testing>) {
        self.finish_change();
        self.heads_at = None;
        match result {
            Ok(true) => {
                (self.testing, self.trying) = (None, None);
                self.message = Some((t("Reverted").into(), false));
            }
            // It ended meanwhile: how is what the next answer tells.
            Ok(false) => {}
            Err(error) => {
                self.testing = was;
                self.message = Some((error, true));
            }
        }
    }
}

impl Global for DisplaysStudio {}

fn st(cx: &mut gpui::App) -> &mut DisplaysStudio {
    cx.default_global::<DisplaysStudio>()
}

/// A profile card's round button.
fn profile_action(id: impl Into<gpui::ElementId>, glyph: &'static str, hint: &'static str, danger: bool, p: &MandaraPalette) -> gpui::Stateful<gpui::Div> {
    let hover = if danger { p.urgent_coral.with_alpha(ALPHA_14) } else { p.on_surface.with_alpha(ALPHA_8) };
    div()
        .id(id)
        .flex_none()
        .size(px(DIM_34_PX))
        .rounded_full()
        .row()
        .items_center()
        .justify_center()
        .cursor_pointer()
        .hover(move |s| s.bg(hover.hsla()))
        .tooltip(tip(hint, p))
        .child(icon(glyph, ICON_14_PX, p.on_surface_variant))
}

/// Saves the arrangement on the screens with `into`, or says why not.
fn save_arrangement(cx: &mut gpui::App, into: impl FnOnce(&mut ShellConfig, Vec<OutputConfig>) + 'static) {
    let now = super::display_control::to_save(cx);
    cx.spawn(async move |cx| {
        let now = now.await;
        cx.update(|cx| {
            match now {
                Ok(outputs) => update_config(cx, move |c| into(c, outputs)),
                Err(error) => st(cx).message = Some((error, true)),
            }
            cx.refresh_windows();
        });
    })
    .detach();
}

// ── Pure geometry (unit-tested) ─────────────────────────────────────────────

/// Logical rectangle `(x, y, w, h)` of an output config.
pub(crate) fn logical_rect(c: &OutputConfig) -> (f32, f32, f32, f32) {
    let s = c.scale.filter(|s| *s > 0.0).unwrap_or(1.0);
    let (w, h) = (
        c.width.map(|w| w as f32).unwrap_or(FALLBACK_W) / s,
        c.height.map(|h| h as f32).unwrap_or(FALLBACK_H) / s,
    );
    let (w, h) = if c.transform.is_some_and(Transform::swaps_axes) {
        (h, w)
    } else {
        (w, h)
    };
    (c.x.unwrap_or(0) as f32, c.y.unwrap_or(0) as f32, w, h)
}

/// Maps logical space onto the canvas: `(scale, origin_x, origin_y)` such
/// that canvas = (logical − origin) × scale + centring offset.
pub(crate) fn fit_canvas(
    rects: &[(f32, f32, f32, f32)],
    w: f32,
    h: f32,
    pad: f32,
) -> (f32, f32, f32) {
    if rects.is_empty() {
        return (1.0, 0.0, 0.0);
    }
    let (min_x, min_y) = rects
        .iter()
        .fold((f32::MAX, f32::MAX), |(a, b), r| (a.min(r.0), b.min(r.1)));
    let (max_x, max_y) = rects.iter().fold((f32::MIN, f32::MIN), |(a, b), r| {
        (a.max(r.0 + r.2), b.max(r.1 + r.3))
    });
    let (span_w, span_h) = ((max_x - min_x).max(1.0), (max_y - min_y).max(1.0));
    let scale = ((w - 2.0 * pad) / span_w)
        .min((h - 2.0 * pad) / span_h)
        .max(f32::EPSILON);
    // Centre the arrangement.
    let ox = min_x - ((w / scale) - span_w) / 2.0;
    let oy = min_y - ((h / scale) - span_h) / 2.0;
    (scale, ox, oy)
}

/// Snaps a moving rectangle's position to the edges of `others`.
pub(crate) fn snap(
    x: f32,
    y: f32,
    w: f32,
    h: f32,
    others: &[(f32, f32, f32, f32)],
    threshold: f32,
) -> (f32, f32) {
    let best = |value: f32, candidates: &mut dyn Iterator<Item = f32>| -> f32 {
        candidates
            .filter(|c| (c - value).abs() <= threshold)
            .min_by(|a, b| (a - value).abs().total_cmp(&(b - value).abs()))
            .unwrap_or(value)
    };
    let sx = best(
        x,
        &mut others
            .iter()
            .flat_map(|o| [o.0, o.0 + o.2, o.0 - w, o.0 + o.2 - w]),
    );
    let sy = best(
        y,
        &mut others
            .iter()
            .flat_map(|o| [o.1, o.1 + o.3, o.1 - h, o.1 + o.3 - h]),
    );
    (sx, sy)
}

/// Shifts the arrangement so its top-left corner is at 0,0.
pub(crate) fn normalize(draft: &mut [OutputConfig]) {
    let on: Vec<&OutputConfig> = draft.iter().filter(|c| c.enabled).collect();
    let (Some(min_x), Some(min_y)) = (
        on.iter().filter_map(|c| c.x).min(),
        on.iter().filter_map(|c| c.y).min(),
    ) else {
        return;
    };
    for c in draft.iter_mut().filter(|c| c.enabled) {
        c.x = c.x.map(|x| x - min_x);
        c.y = c.y.map(|y| y - min_y);
    }
}

/// Rates within this of a whole number print without decimals, Hz.
const WHOLE_HZ_EPSILON: f32 = 0.005;

fn rate_label(mhz: u32) -> String {
    let hz = mhz as f32 / MHZ_PER_HZ;
    if (hz - hz.round()).abs() < WHOLE_HZ_EPSILON {
        format!("{:.0} Hz", hz.round())
    } else {
        format!("{hz:.2} Hz")
    }
}

/// `3840×2160 · 60 Hz · 150%` for the canvas.
fn mode_label(c: &OutputConfig) -> String {
    let mut parts = Vec::new();
    if let (Some(w), Some(h)) = (c.width, c.height) {
        parts.push(format!("{w}×{h}"));
    }
    if let Some(r) = c.refresh_mhz.filter(|r| *r > 0) {
        parts.push(rate_label(r));
    }
    if let Some(s) = c.scale {
        parts.push(format!("{:.0}%", s * PERCENT));
    }
    parts.join(" · ")
}

/// Which group comes first (`MANDARA_STUDIO_DISPLAYS_GROUP=arrangement|
/// screens|profiles|brightness|night`): screenshots and layout checks of the lower
/// groups without scrolling.
fn first_group() -> &'static str {
    static GROUP: std::sync::OnceLock<String> = std::sync::OnceLock::new();
    GROUP.get_or_init(|| std::env::var("MANDARA_STUDIO_DISPLAYS_GROUP").unwrap_or_default())
}

fn transform_label(t: Transform) -> &'static str {
    match t {
        Transform::Normal => tk("Normal"),
        Transform::Rotate90 => tk("90°"),
        Transform::Rotate180 => tk("180°"),
        Transform::Rotate270 => tk("270°"),
        Transform::Flipped => tk("Flipped"),
        Transform::Flipped90 => tk("Flipped 90°"),
        Transform::Flipped180 => tk("Flipped 180°"),
        Transform::Flipped270 => tk("Flipped 270°"),
    }
}

/// The glyph of a part of the shell (Shell on each display).
fn surface_icon(k: SurfaceKind) -> &'static str {
    match k {
        SurfaceKind::Bar => "window",
        SurfaceKind::Osd => "volume-high",
        SurfaceKind::Notifications => "bell",
        SurfaceKind::Wallpaper => "image",
        SurfaceKind::Dock => "box",
        SurfaceKind::Overlays => "search",
    }
}

fn surface_label(k: SurfaceKind) -> &'static str {
    match k {
        SurfaceKind::Bar => tk("Bar"),
        SurfaceKind::Osd => tk("On-Screen Displays"),
        SurfaceKind::Notifications => tk("Notifications"),
        SurfaceKind::Wallpaper => tk("Wallpaper"),
        SurfaceKind::Dock => tk("Dock"),
        SurfaceKind::Overlays => tk("Launcher & pop-ups"),
    }
}

/// The bar a displays edit targets: the one the Bars page sent here (an
/// extra bar's own `[bars.<id>.displays]`), or the primary bar.
fn target_bar<'a>(
    cfg: &'a ShellConfig,
    bar: Option<&str>,
) -> &'a mandara_config::BarConfig {
    bar.and_then(|id| cfg.bars.get(id)).unwrap_or_else(|| cfg.bar())
}

/// [`target_bar`], mutably. `None` as the target means the primary bar.
/// An explicit id that no longer exists yields `None` so an edit cannot
/// redirect onto the primary.
fn target_bar_mut<'a>(
    cfg: &'a mut ShellConfig,
    bar: Option<&str>,
) -> Option<&'a mut mandara_config::BarConfig> {
    match bar {
        None => Some(cfg.bar_mut()),
        Some(id) => cfg.bars.get_mut(id),
    }
}

/// The bar's displays live on the bar itself (`[bars.<id>.displays]`);
/// every other surface keeps its entry in `[displays.surfaces]`.
fn surface_set<'a>(
    cfg: &'a ShellConfig,
    kind: SurfaceKind,
    bar: Option<&str>,
) -> &'a mandara_config::outputs::ScreenSet {
    if kind == SurfaceKind::Bar {
        &target_bar(cfg, bar).displays
    } else {
        cfg.displays.surfaces.get(kind)
    }
}

fn with_surface_set(
    c: &mut ShellConfig,
    kind: SurfaceKind,
    bar: Option<&str>,
    edit: impl FnOnce(&mut mandara_config::outputs::ScreenSet),
) {
    if kind == SurfaceKind::Bar {
        if let Some(b) = target_bar_mut(c, bar) {
            edit(&mut b.displays);
        }
    } else {
        edit(c.displays.surfaces.get_mut(kind));
    }
}

/// What a surface's assignment currently reads as: "All displays", "Main
/// display" or the listed connectors.
fn assignment_summary(cfg: &ShellConfig, kind: SurfaceKind, bar: Option<&str>) -> String {
    let set = surface_set(cfg, kind, bar);
    // The dock's own older "first display" choice still applies until one is
    // picked here (`ShellConfig::dock_on_output`).
    if kind == SurfaceKind::Dock
        && *set == Default::default()
        && cfg.dock.displays == mandara_config::workflow::DockDisplays::Primary
    {
        return t("First display").into();
    }
    match set.show_on {
        ScreenChoice::Selected if !set.outputs.is_empty() => mandara_i18n::list(&set.outputs),
        ScreenChoice::Primary => t("Main display").into(),
        _ => t("All displays").into(),
    }
}

impl StudioView {
    /// A compact card on a surface's own page (Bar, Dock) pointing at the
    /// Displays page, where every surface's displays are chosen in one place.
    pub(super) fn displays_link(
        &mut self,
        kind: SurfaceKind,
        bar: Option<String>,
        cfg: &ShellConfig,
        p: &MandaraPalette,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let rtl = mandara_i18n::language().is_rtl();
        card(p)
            .child(
                div()
                    .row()
                    .flex_wrap()
                    .items_center()
                    .gap(px(SPACE_14_PX))
                    .child(icon("monitor", ICON_17_PX, p.primary))
                    .child(div().flex_1().min_w(px(DIM_150_PX)).row().flex_col().when(rtl, |el| el.items_end()).child(heading(
                        tf("Shows on: {displays}", &[("displays", &assignment_summary(cfg, kind, bar.as_deref()))]),
                        tf("Pick the displays for the {surface} under Displays → Shell on each display", &[("surface", &tr(surface_label(kind)).to_lowercase())]),
                        p,
                    )))
                    .child(button(SharedString::from(format!("displays-link-{}", kind.id())), "monitor", t("Choose displays"), false, p).on_click(cx.listener(move |this, _: &ClickEvent, _, cx| {
                        this.show(Section::Displays, cx);
                        // The Displays page's Bar row edits this bar.
                        this.displays_bar = bar.clone();
                        cx.notify();
                    }))),
            )
            .into_any_element()
    }
}

fn persistence_help(cfg: &ShellConfig) -> &'static str {
    if cfg.compositor.outputs.is_empty() {
        tk("Off: the compositor's own config decides at the next start")
    } else {
        tk("Mandara restores this arrangement when the shell starts.")
    }
}

fn running_target() -> Option<Target> {
    // Sway and scroll leave XDG_CURRENT_DESKTOP to the session: their
    // sockets say it.
    if let Some(kind) = mandara_compositor::detected() {
        return Some(kind.target());
    }
    match std::env::var("XDG_CURRENT_DESKTOP")
        .unwrap_or_default()
        .to_lowercase()
        .as_str()
    {
        d if d.contains("mango") => Some(Target::Mango),
        d if d.contains("niri") => Some(Target::Niri),
        d if d.contains("hyprland") => Some(Target::Hyprland),
        d if d.contains("umbriel") => Some(Target::Umbriel),
        d if d.split(':').any(|name| name == "scroll") => Some(Target::Scroll),
        d if d.split(':').any(|name| name == "dwl") => Some(Target::Dwl),
        d if d.contains("sway") => Some(Target::Sway),
        d if d.contains("aqueous") => Some(Target::Aqueous),
        d if d.contains("labwc") => Some(Target::Labwc),
        d if d.contains("cosmic") => Some(Target::Cosmic),
        d if d.contains("driftwm") => Some(Target::Drift),
        d if d.contains("pinnacle") => Some(Target::Pinnacle),
        d if d.split(':').any(|name| name == "jay") => Some(Target::Jay),
        d if d.contains("river") => Some(Target::River),
        d if d.contains("kde") || d.contains("plasma") || d.contains("kwin") => Some(Target::KWin),
        _ => None,
    }
}

fn shell_output_names(
    heads: &Result<Vec<outputs::Head>, String>,
    fallback: &[mandara_core::OutputGeometry],
) -> Vec<String> {
    match heads {
        Ok(heads) => heads
            .iter()
            .filter(|h| h.enabled)
            .map(|h| h.name.clone())
            .collect(),
        Err(_) => fallback.iter().map(|o| o.name.clone()).collect(),
    }
}

/// The banner of a change being tested: the seconds left, Keep and Revert.
/// Afterwards, that it is being undone, or couldn't be.
fn test_banner(testing: Testing, p: &MandaraPalette, cx: &mut Context<StudioView>) -> gpui::Div {
    let (symbol, text) = match testing {
        Testing::Until(at) => {
            let left = at.saturating_duration_since(Instant::now()).as_secs() + 1;
            ("timer", tf("Keep these display settings? Reverting in {seconds} s", &[("seconds", &left)]))
        }
        Testing::Reverting => ("timer", t("Reverting…").into()),
        Testing::Failed => ("alert", t("The previous arrangement couldn't be restored").into()),
    };
    div()
        .row()
        .flex_wrap()
        .items_center()
        .gap(px(SPACE_10_PX))
        .p(px(SPACE_12_PX))
        .rounded(px(RADIUS_14_PX))
        .bg(p.warning_amber.with_alpha(ALPHA_14).hsla())
        .child(icon(symbol, ICON_16_PX, p.warning_amber))
        .child(
            div()
                .flex_1()
                .min_w(px(DIM_200_PX))
                .font_weight(FontWeight::MEDIUM)
                .font_features(mandara_ui::fonts::tabular_nums())
                .child(mandara_ui::bidi::paragraph(text)),
        )
        .children(matches!(testing, Testing::Until(_)).then(||
            button("display-keep", "check", t("Keep"), true, p).on_click(cx.listener(
                |_, _: &ClickEvent, _, cx| {
                    if st(cx).busy {
                        return;
                    }
                    st(cx).begin_change();
                    let keep = super::display_control::keep(cx);
                    cx.spawn(async move |this, cx| {
                        let result = keep.await;
                        let _ = this.update(cx, |_, cx| {
                            let kept = matches!(result, Ok(true));
                            st(cx).kept(result);
                            // A failed one can be kept again.
                            if kept && let Some(id) = st(cx).trying.take() {
                                update_config(cx, |c| c.displays.last_profile = id);
                            }
                            cx.notify();
                        });
                    })
                    .detach();
                    cx.notify();
                },
            )),
        ))
        .children((testing != Testing::Reverting).then(||
            button("display-revert", "undo", t("Revert"), false, p).on_click(cx.listener(
                |_, _: &ClickEvent, _, cx| {
                    if st(cx).busy {
                        return;
                    }
                    st(cx).begin_change();
                    st(cx).message = None;
                    let was = st(cx).testing.replace(Testing::Reverting);
                    let task = super::display_control::revert(cx);
                    cx.spawn(async move |this, cx| {
                        let r = task.await;
                        let _ = this.update(cx, |_, cx| {
                            st(cx).reverted(r, was);
                            cx.notify();
                        });
                    })
                    .detach();
                    cx.notify();
                },
            )),
        ))
        .children((testing == Testing::Failed).then(||
            button("display-dismiss", "check", t("Dismiss"), false, p).on_click(cx.listener(
                |_, _: &ClickEvent, _, cx| {
                    if st(cx).busy {
                        return;
                    }
                    st(cx).begin_change();
                    let task = super::display_control::dismiss(cx);
                    cx.spawn(async move |this, cx| {
                        let result = task.await;
                        let _ = this.update(cx, |_, cx| {
                            st(cx).dismissed(result);
                            cx.notify();
                        });
                    })
                    .detach();
                    cx.notify();
                },
            )),
        ))
}

impl StudioView {
    /// Re-reads the heads (and resets the draft) off the UI thread.
    fn load_heads(cx: &mut Context<Self>) {
        st(cx).heads_at = Some(Instant::now());
        let generation = st(cx).generation;
        let task = super::display_control::heads(cx);
        cx.spawn(async move |this, cx| {
            let snapshot = task.await;
            let test = snapshot.as_ref().ok().map(|snapshot| (snapshot.state, snapshot.remaining));
            let result = snapshot.map(|snapshot| snapshot.heads);
            let fallback = if result.is_err() {
                mandara_services::runtime::unblock(|| {
                    mandara_core::query_outputs().unwrap_or_default()
                })
                .await
            } else {
                Vec::new()
            };
            let names = shell_output_names(&result, &fallback);
            let _ = this.update(cx, |_, cx| {
                let s = st(cx);
                if !s.accepts(generation) {
                    return;
                }
                if let Ok(heads) = &result {
                    let fresh: Vec<OutputConfig> =
                        heads.iter().map(outputs::Head::to_config).collect();
                    s.refresh_draft(fresh);
                    s.selected = s.selected.min(heads.len().saturating_sub(1));
                }
                match test {
                    Some((state, remaining)) => s.heard(state, remaining),
                    // Not heard from: a test may go on, so it is still
                    // known whose it is.
                    None => s.testing = None,
                }
                s.heads = Some(result);
                s.output_names = names;
                cx.notify();
            });
        })
        .detach();
    }

    /// The Displays plugin was switched off or removed.
    pub(super) fn release_displays(&mut self, cx: &mut Context<Self>) {
        let s = st(cx);
        *s = std::mem::take(s).released();
    }

    /// Reads what the page needs once per visit. Monitors are asked about
    /// their brightness only while the plugin is `on`.
    fn load_once(on: bool, cx: &mut Context<Self>) {
        let s = st(cx);
        let (need_support, need_ddc, epoch) = (s.support.is_none(), on && s.ddc.is_none(), s.ddc_epoch);
        if need_support {
            s.support = Some(GammaSupport::Unknown);
        }
        if need_ddc {
            s.ddc = Some((ddc::Access::Ready, Vec::new()));
        }
        if need_support {
            cx.spawn(async move |this, cx| {
                let support = cx
                    .background_executor()
                    .spawn(async { mandara_services::gamma::probe() })
                    .await;
                let _ = this.update(cx, |_, cx| {
                    st(cx).support = Some(support);
                    cx.notify();
                });
            })
            .detach();
        }
        if need_ddc {
            cx.spawn(async move |this, cx| {
                let found = cx
                    .background_executor()
                    .spawn(async {
                        let access = ddc::access();
                        let list = if access == ddc::Access::Ready {
                            ddc::monitors()
                        } else {
                            Vec::new()
                        };
                        (access, list)
                    })
                    .await;
                let _ = this.update(cx, |_, cx| {
                    let s = st(cx);
                    if s.ddc_epoch != epoch {
                        return;
                    }
                    s.ddc_shown = found
                        .1
                        .iter()
                        .map(|m| (m.place.clone(), m.percent()))
                        .collect();
                    s.ddc = Some(found);
                    cx.notify();
                });
            })
            .detach();
        }
        let s = st(cx);
        if on && s.user_rules.is_none() {
            s.user_rules = Some(running_target().map(user_output_rules).unwrap_or_default());
        }
        if s.clients.is_none() {
            s.clients = Some(Vec::new());
            if let Some(task) = crate::perf::query(&["compositor", "clients"], cx) {
                cx.spawn(async move |this, cx| {
                    let list = task
                        .await
                        .and_then(|v| {
                            serde_json::from_value::<Vec<ClientInfo>>(v).map_err(|e| e.to_string())
                        })
                        .unwrap_or_default();
                    let _ = this.update(cx, |_, cx| {
                        let mut ids: Vec<String> = list
                            .into_iter()
                            .map(|c| c.app_id)
                            .filter(|a| !a.is_empty() && a != mandara_core::STUDIO_APP_ID)
                            .collect();
                        ids.sort();
                        ids.dedup();
                        st(cx).clients = Some(ids);
                        cx.notify();
                    });
                })
                .detach();
            }
        }
    }

    fn load_night(cx: &mut Context<Self>) {
        st(cx).night_at = Some(Instant::now());
        let Some(task) = crate::perf::query(&["nightlight", "status"], cx) else {
            return;
        };
        cx.spawn(async move |this, cx| {
            let v = task.await.ok();
            let _ = this.update(cx, |_, cx| {
                st(cx).night = v;
                cx.notify();
            });
        })
        .detach();
    }

    /// Runs while the page is visible: countdown, refreshes.
    fn ensure_loop(cx: &mut Context<Self>) {
        if st(cx).alive {
            return;
        }
        st(cx).alive = true;
        cx.spawn(async move |this, cx| {
            loop {
                cx.background_executor().timer(TICK).await;
                let on_page = this
                    .update(cx, |v, _| {
                        v.section == Section::Displays && v.query.is_empty()
                    })
                    .unwrap_or(false);
                if !on_page {
                    let _ = this.update(cx, |_, cx| {
                        st(cx).left();
                    });
                    return;
                }
                let _ = this.update(cx, |_, cx| {
                    let s = st(cx);
                    s.tick(Instant::now());
                    let (heads_due, night_due) = (
                        s.heads_due(Instant::now()),
                        s.night_at.is_none_or(|t| t.elapsed() >= NIGHT_REFRESH),
                    );
                    if heads_due {
                        Self::load_heads(cx);
                    }
                    if night_due {
                        Self::load_night(cx);
                    }
                    if st(cx).testing.is_some() {
                        cx.notify();
                    }
                });
            }
        })
        .detach();
    }

    pub(super) fn displays_page(
        &mut self,
        cfg: &ShellConfig,
        p: &MandaraPalette,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let on = is_on(displays::ID, cx);
        Self::ensure_loop(cx);
        Self::load_once(on, cx);
        if std::mem::take(&mut st(cx).type_name) {
            super::form::type_over(PROFILE_NAME_FIELD, window, cx);
        }
        if st(cx).heads.is_none() && st(cx).heads_at.is_none() {
            Self::load_heads(cx);
        }
        let display = mandara_ui::fonts::fonts(cx).display.clone();
        // Arrangement and the selected display, which displays show which
        // parts of the shell, profiles, brightness and the night light.
        let screens = page_section(
            section_head(
                t("Shell on each display"),
                if on {
                    t("Pick the displays each part of the shell appears on. Main display follows the one marked as main above.")
                } else {
                    t("Pick the displays each part of the shell appears on.")
                },
                vec![],
                display.clone(),
                p,
            ),
            [self.surface_screens(cfg, p, cx)],
        );
        let night = self.night_light_section(cfg, p, &display, cx);
        let mut groups = if on {
            vec![
                ("arrangement", self.arrangement(cfg, p, &display, cx)),
                ("screens", screens),
                ("profiles", self.profiles_section(cfg, p, &display, cx)),
                ("brightness", self.external_brightness(cfg, p, &display, cx)),
                ("night", night),
            ]
        } else {
            // Off, the plugin's offer takes the place of what it owns. A
            // change still being tested can always be kept or undone first.
            let pending = self.pending_change(p, cx);
            let gate = self.plugin_gate(displays::ID, &DISPLAYS_GATE, p, window, cx);
            let offer = div().row().flex_col().gap(px(SPACE_14_PX)).children(pending).child(gate).into_any_element();
            vec![("arrangement", offer), ("screens", screens), ("brightness", self.brightness_keys(cfg, p, &display, cx)), ("night", night)]
        };
        if let Some(i) = groups.iter().position(|(name, _)| *name == first_group()) {
            let g = groups.remove(i);
            groups.insert(0, g);
        }
        div()
            .row()
            .flex_col()
            .gap(px(PAGE_SECTION_GAP_PX))
            .children(groups.into_iter().map(|(_, g)| g))
            .into_any_element()
    }

    /// The Displays registry rows of `groups` (folds).
    fn display_rows(
        &mut self,
        groups: &'static [&'static str],
        cfg: &ShellConfig,
        p: &MandaraPalette,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        self.rows(
            registry::in_section(Section::Displays)
                .filter(|s| groups.contains(&s.group) && !s.path.starts_with("/night_light/")),
            cfg,
            p,
            cx,
        )
    }

    /// A change still being tested while the plugin is off, or how keeping
    /// or undoing it went.
    fn pending_change(&mut self, p: &MandaraPalette, cx: &mut Context<Self>) -> Option<AnyElement> {
        let s = st(cx);
        let message = s.message.clone();
        let banner = s.testing.map(|testing| test_banner(testing, p, cx).into_any_element());
        let note = message.map(|(text, error)| super::form::note(&text, error, p));
        (banner.is_some() || note.is_some()).then(|| div().row().flex_col().gap(px(SPACE_10_PX)).children(banner).children(note).into_any_element())
    }

    // ── Arrangement ─────────────────────────────────────────────────────────

    fn arrangement(
        &mut self,
        cfg: &ShellConfig,
        p: &MandaraPalette,
        display: &SharedString,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        // How arranging works, only where there is something to arrange.
        let help = match &st(cx).heads {
            Some(Ok(heads)) if !heads.is_empty() => t(
                "Edges snap together. Changes apply only when you press Apply, and come back on their own unless you keep them.",
            ),
            _ => "",
        };
        let head = || {
            section_head(
                t("Arrangement"),
                help,
                vec![],
                display.clone(),
                p,
            )
        };
        let heads = match st(cx).heads.clone() {
            None => {
                return page_section(
                    head(),
                    [card(p)
                        .child(
                            div()
                                .text_color(p.on_surface_variant.hsla())
                                .child(t("Reading displays…")),
                        )
                        .into_any_element()],
                );
            }
            Some(Err(e)) => {
                let detail = if running_target() == Some(Target::KWin) {
                    t("Change resolution, scale and display arrangement in Plasma System Settings. Shell placement below still applies.").to_string()
                } else {
                    e
                };
                return page_section(
                    head(),
                    [card(p)
                        .child(heading(
                            t("Display configuration isn't available"),
                            detail,
                            p,
                        ))
                        .into_any_element()],
                );
            }
            // Told apart from displays that are turned off, which are listed.
            Some(Ok(h)) if h.is_empty() => {
                return page_section(
                    head(),
                    [card(p)
                        .child(heading(
                            t("Display configuration isn't available"),
                            t("The compositor reports no displays to arrange, as when it runs in a window of another desktop."),
                            p,
                        ))
                        .into_any_element()],
                );
            }
            Some(Ok(h)) => h,
        };
        let s = st(cx);
        let draft = s.draft.clone();
        let selected = s.selected.min(draft.len().saturating_sub(1));
        let dirty = s.baseline != draft;
        let (busy, message, testing) = (s.busy, s.message.clone(), s.testing);

        // Canvas.
        let canvas_w = (self.page.column_w - 2.0 * SPACE_18_PX).max(DIM_200_PX);
        let rects: Vec<(f32, f32, f32, f32)> = draft.iter().map(logical_rect).collect();
        let shown: Vec<(f32, f32, f32, f32)> = draft
            .iter()
            .zip(&rects)
            .filter(|(c, _)| c.enabled)
            .map(|(_, r)| *r)
            .collect();
        let (scale, ox, oy) = fit_canvas(&shown, canvas_w, CANVAS_H_PX, CANVAS_PAD_PX);
        let primary = cfg.displays.primary.clone();
        let mut canvas = div()
            .id("display-canvas")
            .relative()
            .w(px(canvas_w))
            .h(px(CANVAS_H_PX))
            .rounded(px(RADIUS_16_PX))
            .bg(p.surface_dim.hsla())
            .overflow_hidden()
            .on_mouse_move(cx.listener(move |_, e: &MouseMoveEvent, _, cx| {
                let s = st(cx);
                let Some((i, start, (x0, y0))) = s.drag else {
                    return;
                };
                let dx = f32::from(e.position.x - start.x) / scale;
                let dy = f32::from(e.position.y - start.y) / scale;
                let Some(c) = s.draft.get(i) else { return };
                let (_, _, w, h) = logical_rect(c);
                let others: Vec<_> = s
                    .draft
                    .iter()
                    .enumerate()
                    .filter(|(j, o)| *j != i && o.enabled)
                    .map(|(_, o)| logical_rect(o))
                    .collect();
                let (x, y) = snap(
                    x0 as f32 + dx,
                    y0 as f32 + dy,
                    w,
                    h,
                    &others,
                    SNAP_LOGICAL_PX,
                );
                if let Some(c) = s.draft.get_mut(i) {
                    (c.x, c.y) = (Some(x.round() as i32), Some(y.round() as i32));
                }
                cx.notify();
            }))
            .on_mouse_up(
                MouseButton::Left,
                cx.listener(|_, _: &MouseUpEvent, _, cx| {
                    let s = st(cx);
                    if s.drag.take().is_some() {
                        normalize(&mut s.draft);
                        cx.notify();
                    }
                }),
            );
        if shown.is_empty() {
            canvas = canvas.child(
                div()
                    .size_full()
                    .row()
                    .items_center()
                    .justify_center()
                    .text_color(p.on_surface_variant.hsla())
                    .child(t("Every display is off")),
            );
        } else {
            // What the canvas is for, in its corner (under the displays).
            canvas = canvas.child(
                div()
                    .absolute()
                    .top(px(SPACE_10_PX))
                    .inset_start(px(SPACE_14_PX))
                    .row()
                    .items_center()
                    .gap(px(SPACE_6_PX))
                    .text_size(px(TEXT_11_5_PX))
                    .text_color(p.on_surface_variant.with_alpha(ALPHA_70).hsla())
                    .child(icon(
                        "pointer",
                        ICON_12_PX,
                        p.on_surface_variant.with_alpha(ALPHA_70),
                    ))
                    .child(t("Drag displays to arrange them")),
            );
        }
        for (i, (c, r)) in draft
            .iter()
            .zip(&rects)
            .enumerate()
            .filter(|(_, (c, _))| c.enabled)
        {
            let (x, y, w, h) = (
                (r.0 - ox) * scale,
                (r.1 - oy) * scale,
                r.2 * scale,
                r.3 * scale,
            );
            let active = i == selected;
            let is_primary = primary.as_deref() == Some(c.name.as_str());
            let mode = mode_label(c);
            let pos = (c.x.unwrap_or(0), c.y.unwrap_or(0));
            canvas = canvas.child(
                div()
                    .id(("display-rect", i))
                    .absolute()
                    .left(px(x))
                    .top(px(y))
                    .w(px(w.max(1.0)))
                    .h(px(h.max(1.0)))
                    .p(px(SPACE_3_PX))
                    .child(
                        div()
                            .size_full()
                            .rounded(px(RADIUS_10_PX))
                            .bg(if active {
                                p.primary.with_alpha(ALPHA_22).hsla()
                            } else {
                                p.surface_container_high.hsla()
                            })
                            .border_2()
                            .border_color(if active {
                                p.primary.hsla()
                            } else {
                                p.outline.with_alpha(ALPHA_30).hsla()
                            })
                            .cursor_grab()
                            .row()
                            .flex_col()
                            .items_center()
                            .justify_center()
                            .gap(px(SPACE_3_PX))
                            .overflow_hidden()
                            .child(
                                div()
                                    .row()
                                    .items_center()
                                    .gap(px(SPACE_5_PX))
                                    .when(is_primary, |el| {
                                        el.child(icon("pin", ICON_11_PX, p.primary))
                                    })
                                    .child(
                                        div()
                                            .text_size(px(TEXT_13_PX))
                                            .font_weight(FontWeight::SEMIBOLD)
                                            .child(c.name.clone()),
                                    ),
                            )
                            .child(
                                // An upright display is narrow: the mode wraps
                                // inside it, clear of its edges.
                                div()
                                    .w_full()
                                    .px(px(SPACE_6_PX))
                                    .text_center()
                                    .text_size(px(TEXT_11_PX))
                                    .font_features(mandara_ui::fonts::tabular_nums())
                                    .text_color(p.on_surface_variant.hsla())
                                    .child(mode),
                            ),
                    )
                    .on_mouse_down(
                        MouseButton::Left,
                        cx.listener(move |_, e: &MouseDownEvent, _, cx| {
                            let s = st(cx);
                            s.selected = i;
                            s.drag = Some((i, e.position, pos));
                            cx.stop_propagation();
                            cx.notify();
                        }),
                    ),
            );
        }

        // The banner of a change being tested, or the action row; both once
        // it couldn't be undone, as another arrangement may help.
        let banner = testing.map(|testing| test_banner(testing, p, cx));
        let actions = if matches!(testing, Some(Testing::Until(_) | Testing::Reverting)) {
            message.filter(|(_, error)| *error).map(|(text, _)| div().row().child(badge(text, p.urgent_coral)))
        } else {
            let secs = cfg.displays.revert_secs();
            Some(div()
                .row()
                .flex_wrap()
                .items_center()
                .gap(px(SPACE_10_PX))
                .child(
                    button(
                        "display-apply",
                        "check",
                        if busy { t("Applying…") } else { t("Apply") },
                        dirty && !busy,
                        p,
                    )
                    .when(!dirty || busy, |el| el.opacity(ALPHA_50))
                    .tooltip(tip(
                        tf(
                            "Applies now; reverts after {seconds} s unless you keep it",
                            &[("seconds", &secs)],
                        ),
                        p,
                    ))
                    .on_click(cx.listener(move |_, _: &ClickEvent, _, cx| {
                        let s = st(cx);
                        if s.busy || !dirty {
                            return;
                        }
                        s.begin_change();
                        s.message = None;
                        let draft = s.draft.clone();
                        let before = s.baseline.clone();
                        let task =
                            super::display_control::test(Some(before), draft.clone(), secs, cx);
                        cx.spawn(async move |this, cx| {
                            let r = task.await;
                            let _ = this.update(cx, |_, cx| {
                                let s = st(cx);
                                s.finish_change();
                                match r {
                                    Ok(secs) => {
                                        s.trying = None;
                                        s.applied(draft, secs);
                                    }
                                    Err(e) => s.message = Some((e, true)),
                                }
                                s.heads_at = None;
                                cx.notify();
                            });
                        })
                        .detach();
                    })),
                )
                .child(
                    button("display-reset", "refresh", t("Reset"), false, p)
                        .when(!dirty, |el| el.opacity(ALPHA_50))
                        .on_click(cx.listener(|_, _: &ClickEvent, _, cx| {
                            let s = st(cx);
                            if let Some(Ok(h)) = &s.heads {
                                s.draft = h.iter().map(outputs::Head::to_config).collect();
                                s.baseline = s.draft.clone();
                            }
                            s.message = None;
                            cx.notify();
                        })),
                )
                .child(div().flex_1())
                .when_some(message, |el, (text, error)| {
                    el.child(badge(
                        text,
                        if error {
                            p.urgent_coral
                        } else {
                            p.success_emerald
                        },
                    ))
                }))
        };

        // A card per display under the canvas: picks the one edited below
        // (also displays that are off, which the canvas doesn't draw).
        let picker = (draft.len() > 1).then(|| {
            let fit = super::grid::fit(canvas_w, MONITOR_GRID).balanced(draft.len());
            let cards: Vec<AnyElement> = draft
                .iter()
                .enumerate()
                .map(|(i, c)| {
                    let on = i == selected;
                    let is_primary = primary.as_deref() == Some(c.name.as_str());
                    let detail = if c.enabled {
                        mode_label(c)
                    } else {
                        t("Off").to_string()
                    };
                    div()
                        .id(("display-pick", i))
                        .w_full()
                        .h(px(MONITOR_CARD_H_PX))
                        .px(px(SPACE_12_PX))
                        .rounded(px(RADIUS_16_PX))
                        .row()
                        .items_center()
                        .gap(px(SPACE_10_PX))
                        .cursor_pointer()
                        .bg(if on {
                            p.primary.with_alpha(ALPHA_12).hsla()
                        } else {
                            p.surface_container_high.with_alpha(ALPHA_60).hsla()
                        })
                        .border_2()
                        .border_color(if on {
                            p.primary.hsla()
                        } else {
                            gpui::transparent_black()
                        })
                        .when(!on, |el| {
                            el.hover(|s| s.bg(p.primary.with_alpha(ALPHA_8).hsla()))
                        })
                        .child(
                            div()
                                .flex_none()
                                .size(px(DIM_32_PX))
                                .rounded(px(RADIUS_10_PX))
                                .bg(if on {
                                    p.primary.with_alpha(ALPHA_16).hsla()
                                } else {
                                    p.surface_container.hsla()
                                })
                                .row()
                                .items_center()
                                .justify_center()
                                .child(icon(
                                    "monitor",
                                    ICON_15_PX,
                                    if c.enabled {
                                        p.primary
                                    } else {
                                        p.on_surface_variant
                                    },
                                )),
                        )
                        .child(
                            div()
                                .flex_1()
                                .min_w(px(0.0))
                                .row()
                                .flex_col()
                                .gap(px(SPACE_3_PX))
                                .child(
                                    div()
                                        .truncate()
                                        .text_size(px(TEXT_13_PX))
                                        .font_weight(FontWeight::SEMIBOLD)
                                        .child(c.name.clone()),
                                )
                                .child(
                                    div()
                                        .truncate()
                                        .text_size(px(TEXT_11_PX))
                                        .font_features(mandara_ui::fonts::tabular_nums())
                                        .text_color(p.on_surface_variant.hsla())
                                        .child(detail),
                                ),
                        )
                        .when(is_primary, |el| {
                            el.child(icon("pin", ICON_13_PX, p.primary))
                        })
                        .on_click(cx.listener(move |_, _: &ClickEvent, _, cx| {
                            st(cx).selected = i;
                            cx.notify();
                        }))
                        .into_any_element()
                })
                .collect();
            fit.render(cards)
        });

        let selected_card = draft
            .get(selected)
            .zip(
                heads
                    .iter()
                    .find(|h| draft.get(selected).is_some_and(|c| c.name == h.name)),
            )
            .map(|(c, h)| self.output_card(selected, c, h, cfg, p, cx));
        page_section(
            head(),
            [card(p)
                .gap(px(SPACE_14_PX))
                .child(canvas)
                .children(picker)
                .children(banner)
                .children(actions)
                .into_any_element()]
            .into_iter()
            .chain(selected_card),
        )
    }

    /// Edits draft entry `i` with `f`.
    fn edit(
        i: usize,
        f: impl FnOnce(&mut OutputConfig) + 'static,
    ) -> impl Fn(&ClickEvent, &mut gpui::Window, &mut gpui::App) + 'static {
        let f = std::cell::RefCell::new(Some(f));
        move |_, _, cx| {
            if let (Some(c), Some(f)) = (st(cx).draft.get_mut(i), f.borrow_mut().take()) {
                f(c);
                normalize(&mut st(cx).draft);
            }
            cx.refresh_windows();
        }
    }

    /// The selected display: a header, then one aligned row per setting
    /// (label column, then its chips), divided by hairlines.
    fn output_card(
        &mut self,
        i: usize,
        c: &OutputConfig,
        h: &outputs::Head,
        cfg: &ShellConfig,
        p: &MandaraPalette,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let stack = self.stack_rows;
        let row = |label: &'static str, body: AnyElement| {
            div()
                .row()
                .when(stack, |el| el.flex_col().cross_start().gap(px(SPACE_8_PX)))
                .when(!stack, |el| el.items_center().gap(px(SPACE_18_PX)))
                .py(px(SPACE_12_PX))
                .border_t_1()
                .border_color(p.on_surface.with_alpha(ALPHA_6).hsla())
                .child(
                    div()
                        .flex_none()
                        .when(!stack, |el| el.w(px(OUTPUT_LABEL_W_PX)))
                        .text_size(px(TEXT_13_PX))
                        .font_weight(FontWeight::MEDIUM)
                        .child(mandara_ui::bidi::paragraph(tr(label))),
                )
                .child(div().flex_1().min_w(px(0.0)).child(body))
        };
        let chips = || div().row().flex_wrap().gap(px(SPACE_6_PX));
        let enabled_count = st(cx).draft.iter().filter(|d| d.enabled).count();

        let power = chips()
            .child(
                chip(
                    SharedString::from(format!("d{i}-on")),
                    t("On"),
                    c.enabled,
                    p,
                )
                .on_click(Self::edit(i, |c| c.enabled = true)),
            )
            .child(
                chip(
                    SharedString::from(format!("d{i}-off")),
                    t("Off"),
                    !c.enabled,
                    p,
                )
                .when(c.enabled && enabled_count <= 1, |el| {
                    el.opacity(ALPHA_50)
                        .tooltip(tip(t("At least one display must stay on"), p))
                })
                .on_click({
                    let last = c.enabled && enabled_count <= 1;
                    let set = Self::edit(i, |c| c.enabled = false);
                    move |e, w, cx| {
                        if !last {
                            set(e, w, cx)
                        }
                    }
                }),
            );
        let resolutions = h.resolutions();
        // A display inside another desktop's window reports no modes.
        let any_resolution = !resolutions.is_empty();
        let mut res = chips();
        for (n, (w, hgt)) in resolutions
            .into_iter()
            .take(MAX_RESOLUTIONS)
            .enumerate()
        {
            let active = c.width == Some(w as u32) && c.height == Some(hgt as u32);
            let best = h.refresh_rates(w, hgt).first().copied();
            res = res.child(
                chip(
                    SharedString::from(format!("d{i}-res-{n}")),
                    format!("{w}×{hgt}"),
                    active,
                    p,
                )
                .font_features(mandara_ui::fonts::tabular_nums())
                .on_click(Self::edit(i, move |c| {
                    (c.width, c.height) = (Some(w as u32), Some(hgt as u32));
                    c.refresh_mhz = best.map(|r| r as u32);
                })),
            );
        }
        let mut rates = chips();
        let mut any_rate = false;
        if let (Some(w), Some(hgt)) = (c.width, c.height) {
            let offered = h.refresh_rates(w as i32, hgt as i32);
            // The offered rate closest to the chosen one is the active chip.
            let closest = c.refresh_mhz.and_then(|cur| {
                offered
                    .iter()
                    .copied()
                    .min_by_key(|r| (*r as i64 - cur as i64).abs())
            });
            any_rate = !offered.is_empty();
            for (n, r) in offered.into_iter().take(MAX_RATES).enumerate() {
                let active = closest == Some(r);
                rates = rates.child(
                    chip(
                        SharedString::from(format!("d{i}-hz-{n}")),
                        rate_label(r as u32),
                        active,
                        p,
                    )
                    .font_features(mandara_ui::fonts::tabular_nums())
                    .on_click(Self::edit(i, move |c| c.refresh_mhz = Some(r as u32))),
                );
            }
        }
        let current_scale = c.scale.unwrap_or(1.0);
        let mut scales: Vec<f32> = SCALES.to_vec();
        if !scales
            .iter()
            .any(|s| (s - current_scale).abs() < SCALE_EPSILON)
        {
            scales.push(current_scale);
            scales.sort_by(f32::total_cmp);
        }
        let mut scale_row = chips();
        for (n, s) in scales.into_iter().enumerate() {
            scale_row = scale_row.child(
                chip(
                    SharedString::from(format!("d{i}-scale-{n}")),
                    format!("{:.0}%", s * PERCENT),
                    (s - current_scale).abs() < SCALE_EPSILON,
                    p,
                )
                .on_click(Self::edit(i, move |c| c.scale = Some(s))),
            );
        }
        let mut rot = chips();
        let current_t = c.transform.unwrap_or_default();
        for (n, tr_) in Transform::ALL.into_iter().enumerate() {
            rot = rot.child(
                chip(
                    SharedString::from(format!("d{i}-rot-{n}")),
                    tr(transform_label(tr_)),
                    tr_ == current_t,
                    p,
                )
                .on_click(Self::edit(i, move |c| c.transform = Some(tr_))),
            );
        }
        let vrr = h.adaptive_sync.map(|_| {
            let cur = c.vrr.unwrap_or_default();
            chips()
                .child(chip(SharedString::from(format!("d{i}-vrr-off")), t("Off"), cur == VrrMode::Off, p).on_click(Self::edit(i, |c| c.vrr = Some(VrrMode::Off))))
                .child(chip(SharedString::from(format!("d{i}-vrr-on")), t("On"), cur == VrrMode::On, p).on_click(Self::edit(i, |c| c.vrr = Some(VrrMode::On))))
                .child(chip(SharedString::from(format!("d{i}-vrr-fs")), t("Fullscreen only"), cur == VrrMode::Fullscreen, p).tooltip(tip(t("Hyprland, Niri and Umbriel switch it per fullscreen window; MangoWM, Sway and scroll treat it as on"), p)).on_click(Self::edit(i, |c| c.vrr = Some(VrrMode::Fullscreen))))
        });
        let name = c.name.clone();
        let is_primary = cfg.displays.primary.as_deref() == Some(c.name.as_str());
        let primary = chip(
            SharedString::from(format!("d{i}-primary")),
            if is_primary {
                t("Main display")
            } else {
                t("Make main display")
            },
            is_primary,
            p,
        )
        .on_click(move |_, _, cx| {
            let name = name.clone();
            update_config(cx, move |c| c.displays.primary = Some(name));
        });
        let title = if h.make.is_empty() && h.model.is_empty() {
            h.description.clone()
        } else {
            format!("{} {}", h.make, h.model).trim().to_string()
        };
        let mm = (h.physical_mm.0 > 0).then(|| {
            tf(
                "{width} × {height} mm",
                &[("width", &h.physical_mm.0), ("height", &h.physical_mm.1)],
            )
        });
        card(p)
            .gap_0()
            .child(
                div()
                    .row()
                    .flex_wrap()
                    .items_center()
                    .gap(px(SPACE_12_PX))
                    .pb(px(SPACE_14_PX))
                    .child(
                        div()
                            .flex_none()
                            .size(px(DIM_44_PX))
                            .rounded(px(RADIUS_14_PX))
                            .bg(p.primary.with_alpha(ALPHA_14).hsla())
                            .row()
                            .items_center()
                            .justify_center()
                            .child(icon("monitor", ICON_17_PX, p.primary)),
                    )
                    .child(
                        div().flex_1().min_w(px(DIM_180_PX)).child(heading(
                            c.name.clone(),
                            [Some(title), mm]
                                .into_iter()
                                .flatten()
                                .collect::<Vec<_>>()
                                .join(" · "),
                            p,
                        )),
                    )
                    .child(primary),
            )
            .child(row(tk("Power"), power.into_any_element()))
            .when(c.enabled, |el| {
                el.when(any_resolution, |el| el.child(row(tk("Resolution"), res.into_any_element())))
                    .when(any_rate, |el| el.child(row(tk("Refresh rate"), rates.into_any_element())))
                    .child(row(tk("Scale"), scale_row.into_any_element()))
                    .child(row(tk("Rotation"), rot.into_any_element()))
                    .when_some(vrr, |el, v| {
                        el.child(row(tk("Adaptive sync"), v.into_any_element()))
                    })
            })
            .into_any_element()
    }

    /// Opens the name field on profile `id`'s card.
    fn start_naming_profile(id: &str, cx: &mut Context<Self>) {
        let Some(name) = mandara_ui::state::config(cx).read(cx).get().displays.profiles.iter().find(|p| p.id == id).map(|p| p.name.clone()) else { return };
        let s = st(cx);
        (s.naming, s.type_name) = (Some(id.to_string()), true);
        // The field exists before it is filled.
        super::form::input(PROFILE_NAME_FIELD, tk("Name"), false, cx);
        super::form::fill(PROFILE_NAME_FIELD, &name, cx);
        cx.notify();
    }

    /// Calls profile `id` what its name field says (an empty one changes
    /// nothing).
    fn name_profile(id: &str, cx: &mut Context<Self>) {
        let name = super::form::value(PROFILE_NAME_FIELD, cx);
        st(cx).naming = None;
        if !name.is_empty() {
            update_config(cx, |c| {
                let name = DisplayProfile::free_name(&c.displays.profiles, id, &name);
                if let Some(profile) = c.displays.profiles.iter_mut().find(|p| p.id == id) {
                    profile.name = name;
                }
            });
        }
        cx.notify();
    }

    fn profile_name_field(&self, id: &str, cx: &mut Context<Self>) -> AnyElement {
        let field = super::form::input(PROFILE_NAME_FIELD, tk("Name"), false, cx);
        let id = id.to_string();
        div()
            .id("profile-name-field")
            .flex_1()
            .min_w(px(0.0))
            .capture_key_down(cx.listener(move |_, e: &gpui::KeyDownEvent, window, cx| {
                match e.keystroke.key.as_str() {
                    "enter" => Self::name_profile(&id, cx),
                    "escape" => {
                        st(cx).naming = None;
                        window.blur(cx);
                        cx.notify();
                    }
                    _ => return,
                }
                cx.stop_propagation();
            }))
            .child(field)
            .into_any_element()
    }

    /// Profiles: a card each (all the same size), saving the current
    /// arrangement, keeping it after a restart, and the arrangement rows.
    fn profiles_section(
        &mut self,
        cfg: &ShellConfig,
        p: &MandaraPalette,
        display: &SharedString,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let rows = self.display_rows(PROFILE_GROUPS, cfg, p, cx);
        let detail = t(
            "Save the current arrangement; when the same monitors connect again the shell switches to it on its own.",
        );
        let Some(Ok(heads)) = st(cx).heads.clone() else {
            return page_section(
                section_head(t("Profiles"), detail, vec![], display.clone(), p),
                [rows],
            );
        };
        let connected = outputs::identities(&heads);
        let mut cards: Vec<AnyElement> = Vec::with_capacity(cfg.displays.profiles.len());
        for (n, prof) in cfg.displays.profiles.iter().enumerate() {
            let matches = prof.matches(&connected);
            let apply_p = prof.clone();
            let naming = st(cx).naming.as_ref() == Some(&prof.id);
            let title = if naming {
                self.profile_name_field(&prof.id, cx)
            } else {
                div()
                    .flex_1()
                    .min_w(px(0.0))
                    .truncate()
                    .text_size(px(TEXT_14_PX))
                    .font_weight(FontWeight::SEMIBOLD)
                    .child(prof.name.clone())
                    .into_any_element()
            };
            let summary = prof
                .outputs
                .iter()
                .filter(|o| o.enabled)
                .map(|o| match (o.width, o.height) {
                    (Some(w), Some(h)) => format!("{} {w}×{h}", o.name),
                    _ => o.name.clone(),
                })
                .collect::<Vec<_>>()
                .join(" · ");
            let row = div().flex_none().h(px(DIM_34_PX)).row().items_center().gap(px(SPACE_8_PX));
            let actions = if naming {
                let id = prof.id.clone();
                row.child(button("profile-name-save", "check", t("Save"), true, p).on_click(cx.listener(move |_, _: &ClickEvent, _, cx| Self::name_profile(&id, cx)))).child(
                    button("profile-name-cancel", "close", t("Cancel"), false, p).on_click(cx.listener(|_, _: &ClickEvent, _, cx| {
                        st(cx).naming = None;
                        cx.notify();
                    })),
                )
            } else {
                let (name_id, save_id, del_id) = (prof.id.clone(), prof.id.clone(), prof.id.clone());
                row.child(
                    button(
                        SharedString::from(format!("profile-apply-{n}")),
                        "check",
                        t("Apply"),
                        false,
                        p,
                    )
                    .tooltip(tip(t("Apply this profile"), p))
                    .on_click(cx.listener(
                        move |_, _: &ClickEvent, _, cx| {
                            if st(cx).busy {
                                return;
                            }
                            let profile = apply_p.clone();
                            let id = profile.id.clone();
                            let secs = mandara_ui::state::config(cx)
                                .read(cx)
                                .get()
                                .displays
                                .revert_secs();
                            st(cx).begin_change();
                            let draft = st(cx).draft.clone();
                            let task = super::display_control::test(
                                None,
                                profile.outputs.clone(),
                                secs,
                                cx,
                            );
                            cx.spawn(async move |this, cx| {
                                let r = task.await;
                                let _ = this.update(cx, |_, cx| {
                                    let s = st(cx);
                                    s.finish_change();
                                    match r {
                                        Ok(secs) => {
                                            s.applied(draft, secs);
                                            s.trying = Some(id);
                                        }
                                        Err(e) => s.message = Some((e, true)),
                                    }
                                    s.heads_at = None;
                                    cx.notify();
                                });
                            })
                            .detach();
                        },
                    )),
                )
                .child(div().flex_1())
                .child(profile_action(("profile-save-here", n), "refresh", t("Save the current arrangement here"), false, p).on_click(move |_, _, cx| {
                    let id = save_id.clone();
                    save_arrangement(cx, move |c, outputs| {
                        if let Some(profile) = c.displays.profiles.iter_mut().find(|p| p.id == id) {
                            profile.outputs = outputs;
                            c.displays.last_profile = id;
                        }
                    });
                }))
                .child(profile_action(("profile-name", n), "pencil", t("Rename"), false, p).on_click(cx.listener(move |_, _: &ClickEvent, _, cx| Self::start_naming_profile(&name_id, cx))))
                .child(profile_action(("profile-del", n), "trash", t("Delete"), true, p).on_click(move |_, _, cx| {
                    let id = del_id.clone();
                    update_config(cx, move |c| c.displays.profiles.retain(|p| p.id != id));
                }))
            };
            cards.push(
                div()
                    .id(("profile", n))
                    .w_full()
                    .h(px(PROFILE_CARD_H_PX))
                    .p(px(PROFILE_PAD_PX))
                    .clip_rounded()
                    .rounded(px(RADIUS_20_PX))
                    .bg(p.surface_container.hsla())
                    .border_2()
                    .border_color(if matches {
                        p.primary.with_alpha(ALPHA_55).hsla()
                    } else {
                        p.outline.with_alpha(ALPHA_12).hsla()
                    })
                    .row()
                    .flex_col()
                    .gap(px(PROFILE_GAP_PX))
                    .child(
                        div()
                            .flex_none()
                            .h(px(DIM_36_PX))
                            .row()
                            .items_center()
                            .gap(px(SPACE_10_PX))
                            .child(
                                div()
                                    .flex_none()
                                    .size(px(DIM_36_PX))
                                    .rounded(px(RADIUS_12_PX))
                                    .bg(if matches {
                                        p.primary.with_alpha(ALPHA_16).hsla()
                                    } else {
                                        p.surface_container_high.hsla()
                                    })
                                    .row()
                                    .items_center()
                                    .justify_center()
                                    .child(icon(
                                        "monitor",
                                        ICON_16_PX,
                                        if matches {
                                            p.primary
                                        } else {
                                            p.on_surface_variant
                                        },
                                    )),
                            )
                            .child(title)
                            .when(matches && !naming, |el| {
                                el.child(badge(t("Connected"), p.success_emerald))
                            }),
                    )
                    .child(
                        div()
                            .flex_none()
                            .h(px(LEADING_16_PX))
                            .truncate()
                            .text_size(px(TEXT_11_5_PX))
                            .line_height(px(LEADING_16_PX))
                            .font_features(mandara_ui::fonts::tabular_nums())
                            .text_color(p.on_surface_variant.hsla())
                            .child(summary),
                    )
                    .child(actions)
                    .into_any_element(),
            );
        }
        let list = if cards.is_empty() {
            card(p)
                .child(
                    div()
                        .row()
                        .items_center()
                        .gap(px(SPACE_10_PX))
                        .child(icon("bookmark", ICON_15_PX, p.on_surface_variant))
                        .child(
                            div()
                                .text_size(px(TEXT_12_5_PX))
                                .text_color(p.on_surface_variant.hsla())
                                .child(t("No profiles yet")),
                        ),
                )
                .into_any_element()
        } else {
            let n = cards.len();
            super::grid::fit(self.page.column_w, PROFILE_GRID)
                .balanced(n)
                .render(cards)
        };
        let default_name = heads
            .iter()
            .filter(|h| h.enabled)
            .map(|h| {
                if h.model.is_empty() {
                    h.name.clone()
                } else {
                    h.model.clone()
                }
            })
            .collect::<Vec<_>>()
            .join(" + ");
        let save = button("profile-save", "plus", t("Save as profile"), false, p).on_click(cx.listener(move |_, _: &ClickEvent, _, cx| {
            // Saved under the monitors' names, with the name open to change.
            let name = default_name.clone();
            let now = super::display_control::to_save(cx);
            cx.spawn(async move |this, cx| {
                let now = now.await;
                let _ = this.update(cx, |_, cx| {
                    match now {
                        Ok(outputs) => {
                            let mut profile = DisplayProfile::new(String::new(), outputs);
                            let id = profile.id.clone();
                            update_config(cx, |c| {
                                profile.name = DisplayProfile::free_name(&c.displays.profiles, &profile.id, &name);
                                c.displays.last_profile = profile.id.clone();
                                c.displays.profiles.push(profile);
                            });
                            Self::start_naming_profile(&id, cx);
                        }
                        Err(error) => st(cx).message = Some((error, true)),
                    }
                    cx.notify();
                });
            })
            .detach();
        }));

        // Persistence to the compositor drop-in.
        let persisted = !cfg.compositor.outputs.is_empty();
        let overlap: Vec<String> = st(cx)
            .user_rules
            .clone()
            .unwrap_or_default()
            .into_iter()
            .filter(|n| heads.iter().any(|h| &h.name == n))
            .collect();
        // The shell also restores saved arrangements on compositors without a drop-in.
        let keep = if persisted {
            button("display-unpersist", "close", t("Stop saving"), false, p)
                .on_click(|_, _, cx| update_config(cx, |c| c.compositor.outputs.clear()))
                .into_any_element()
        } else {
            button(
                "display-persist",
                "download",
                t("Keep after restart"),
                true,
                p,
            )
            .on_click(move |_, _, cx| {
                save_arrangement(cx, |c, outputs| mandara_config::outputs::remember(&mut c.compositor.outputs, outputs));
            })
            .into_any_element()
        };
        let keep_card = card(p)
            .child(
                div()
                    .row()
                    .flex_wrap()
                    .items_center()
                    .gap(px(SPACE_14_PX))
                    .child(div().flex_none().size(px(DIM_36_PX)).rounded(px(RADIUS_12_PX)).bg(if persisted { p.success_emerald.with_alpha(ALPHA_16).hsla() } else { p.surface_container_high.hsla() }).row().items_center().justify_center().child(icon("download", ICON_16_PX, if persisted { p.success_emerald } else { p.on_surface_variant })))
                    .child(div().flex_1().min_w(px(DIM_240_PX)).child(heading(
                        t("Keep after restart"),
                        mandara_i18n::tr(persistence_help(cfg)),
                        p,
                    )))
                    .child(keep),
            )
            .when(!overlap.is_empty(), |el| {
                el.child(
                    div()
                        .row()
                        .items_center()
                        .gap(px(SPACE_8_PX))
                        .px(px(SPACE_12_PX))
                        .py(px(SPACE_8_PX))
                        .rounded(px(RADIUS_12_PX))
                        .bg(p.warning_amber.with_alpha(ALPHA_10).hsla())
                        .child(icon("alert", ICON_14_PX, p.warning_amber))
                        .child(div().flex_1().min_w(px(0.0)).text_size(px(TEXT_12_PX)).text_color(p.on_surface_variant.hsla()).child(mandara_ui::bidi::paragraph(tf("Your own config also sets {outputs}; your line may win over the drop-in", &[("outputs", &mandara_i18n::list(&overlap))])))),
                )
            });
        page_section(
            section_head(
                t("Profiles"),
                detail,
                vec![save.into_any_element()],
                display.clone(),
                p,
            ),
            [list, keep_card.into_any_element(), rows],
        )
    }

    // ── Which displays show what ────────────────────────────────────────────

    fn surface_screens(
        &mut self,
        cfg: &ShellConfig,
        p: &MandaraPalette,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let names = st(cx).output_names.clone();
        let stack = self.stack_rows;
        // The Bars page's link opens this page for one bar's own displays.
        let target = self.displays_bar.clone();
        let mut body = card(p).gap_0().py(px(SPACE_6_PX));
        for (k, kind) in SurfaceKind::ALL.into_iter().enumerate() {
            let set = surface_set(cfg, kind, target.as_deref()).clone();
            let mut chips = div().row().flex_wrap().gap(px(SPACE_6_PX));
            chips = chips
                .child(
                    chip(
                        SharedString::from(format!("show-{}-all", kind.id())),
                        t("All"),
                        set.show_on == ScreenChoice::All,
                        p,
                    )
                    .on_click({
                        let bar = target.clone();
                        move |_, _, cx| {
                            let bar = bar.clone();
                            update_config(cx, move |c| {
                                with_surface_set(c, kind, bar.as_deref(), |s| {
                                    s.show_on = ScreenChoice::All
                                })
                            })
                        }
                    }),
                )
                .child(
                    chip(
                        SharedString::from(format!("show-{}-main", kind.id())),
                        t("Main display"),
                        set.show_on == ScreenChoice::Primary,
                        p,
                    )
                    .on_click({
                        let bar = target.clone();
                        move |_, _, cx| {
                            let bar = bar.clone();
                            update_config(cx, move |c| {
                                with_surface_set(c, kind, bar.as_deref(), |s| {
                                    s.show_on = ScreenChoice::Primary
                                })
                            })
                        }
                    }),
                );
            for (n, name) in names.iter().enumerate() {
                let on =
                    set.show_on == ScreenChoice::Selected && set.outputs.iter().any(|o| o == name);
                let name = name.clone();
                chips = chips.child(
                    chip(
                        SharedString::from(format!("show-{}-{n}", kind.id())),
                        name.clone(),
                        on,
                        p,
                    )
                    .on_click({
                        let bar = target.clone();
                        move |_, _, cx| {
                            let name = name.clone();
                            let bar = bar.clone();
                            update_config(cx, move |c| {
                                with_surface_set(c, kind, bar.as_deref(), |s| {
                                    if s.show_on != ScreenChoice::Selected {
                                        s.show_on = ScreenChoice::Selected;
                                        s.outputs.clear();
                                    }
                                    if let Some(i) = s.outputs.iter().position(|o| *o == name) {
                                        s.outputs.remove(i);
                                    } else {
                                        s.outputs.push(name);
                                    }
                                })
                            });
                        }
                    }),
                );
            }
            body = body.child(
                div()
                    .row()
                    .when(stack, |el| el.flex_col().cross_start().gap(px(SPACE_10_PX)))
                    .when(!stack, |el| el.items_center().gap(px(SPACE_18_PX)))
                    .py(px(SPACE_12_PX))
                    .when(k > 0, |el| {
                        el.border_t_1()
                            .border_color(p.on_surface.with_alpha(ALPHA_6).hsla())
                    })
                    .child(
                        div()
                            .flex_none()
                            .when(!stack, |el| el.w(px(DIM_220_PX)))
                            .row()
                            .items_center()
                            .gap(px(SPACE_10_PX))
                            .child(
                                div()
                                    .flex_none()
                                    .size(px(DIM_32_PX))
                                    .rounded(px(RADIUS_10_PX))
                                    .bg(p.primary.with_alpha(ALPHA_12).hsla())
                                    .row()
                                    .items_center()
                                    .justify_center()
                                    .child(icon(surface_icon(kind), ICON_14_PX, p.primary)),
                            )
                            .child(
                                div()
                                    .flex_1()
                                    .min_w(px(0.0))
                                    .row()
                                    .flex_col()
                                    .gap(px(SPACE_3_PX))
                                    .child(
                                        div()
                                            .truncate()
                                            .text_size(px(TEXT_13_PX))
                                            .font_weight(FontWeight::MEDIUM)
                                            .child(tr(surface_label(kind))),
                                    )
                                    .child(
                                        div()
                                            .truncate()
                                            .text_size(px(TEXT_11_5_PX))
                                            .text_color(p.on_surface_variant.hsla())
                                            .child(assignment_summary(cfg, kind, target.as_deref())),
                                    ),
                            ),
                    )
                    .child(div().flex_1().min_w(px(0.0)).child(chips)),
            );
        }
        body.into_any_element()
    }

    // ── External brightness (DDC/CI) ────────────────────────────────────────

    fn external_brightness(
        &mut self,
        cfg: &ShellConfig,
        p: &MandaraPalette,
        display: &SharedString,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let s = st(cx);
        let wants = s.ddc_wants.clone();
        let shown = s.ddc_shown.clone();
        let min = cfg.displays.brightness.floor_percent();
        let body = match s.ddc.clone() {
            _ if !cfg.displays.brightness.ddc => card(p).child(heading(t("External monitor brightness is off"), t("Turn on “Control external monitors” below."), p)),
            None => card(p).child(div().text_color(p.on_surface_variant.hsla()).child(t("Looking for monitors…"))),
            Some((ddc::Access::NoModule, _)) => card(p).child(heading(
                t("The i2c-dev kernel module isn't loaded"),
                t("Load it now with `sudo modprobe i2c-dev`, and at every boot with `echo i2c-dev | sudo tee /etc/modules-load.d/i2c-dev.conf`."),
                p,
            )),
            Some((ddc::Access::NoPermission { group }, _)) => {
                let g = group.unwrap_or_else(|| "i2c".into());
                card(p).child(heading(t("No permission to talk to your monitors"), tf("Add yourself to the {group} group (`sudo usermod -aG {group} $USER`), then log out and back in.", &[("group", &g)]), p))
            }
            Some((ddc::Access::Ready, list)) if list.is_empty() => card(p).child(heading(t("No external monitor answers DDC/CI"), t("Laptop panels use the brightness keys. For external monitors, turn on DDC/CI in the monitor's own menu."), p)),
            Some((ddc::Access::Ready, list)) => {
                let mut c = card(p).gap(px(SPACE_14_PX));
                for m in list {
                    let percent = shown.get(&m.place).copied().unwrap_or_else(|| m.percent());
                    let (monitor, wants) = (m.clone(), wants.clone());
                    let slider = mandara_ui::kit::slider(SharedString::from(format!("ddc-{}", m.place)), percent as f32 / PERCENT, p, move |f, _, cx| {
                        let v = ((f * PERCENT).round() as u32).clamp(min, PERCENT as u32);
                        st(cx).ddc_shown.insert(monitor.place.clone(), v);
                        if let Some(generation) = wants.want(&monitor.place, v, Instant::now(), WRITE_DEADLINE) {
                            // One writer per monitor; it always sends the newest value.
                            let (monitor, wants) = (monitor.clone(), wants.clone());
                            std::thread::spawn(move || {
                                wants.run_writer(&monitor.place, generation, |v| {
                                    let _ = ddc::set_monitor(&monitor, v as f64, min);
                                });
                            });
                        }
                        cx.refresh_windows();
                    });
                    c = c.child(
                        div()
                            .row()
                            .items_center()
                            .gap(px(SPACE_12_PX))
                            .child(icon("sun", ICON_16_PX, p.primary))
                            .child(div().w(px(DIM_110_PX)).font_weight(FontWeight::MEDIUM).child(m.connector.clone()))
                            .child(div().flex_1().min_w(px(0.0)).child(slider))
                            .child(div().w(px(DIM_44_PX)).text_end().text_size(px(TEXT_12_PX)).font_features(mandara_ui::fonts::tabular_nums()).text_color(p.on_surface_variant.hsla()).child(format!("{percent}%"))),
                    );
                }
                c
            }
        };
        let rows = self.display_rows(BRIGHTNESS_GROUPS, cfg, p, cx);
        let soft_note = card(p).child(
            div()
                .text_color(p.on_surface_variant.hsla())
                .child(mandara_ui::bidi::paragraph(t("Below the hardware floor, dimming is software-based"))),
        );
        page_section(
            section_head(
                t("Monitor brightness"),
                t("External monitors over DDC/CI, and how the brightness keys move them"),
                vec![],
                display.clone(),
                p,
            ),
            [body.into_any_element(), soft_note.into_any_element(), rows],
        )
    }

    /// Monitor brightness while the plugin is off: the brightness keys,
    /// their writes to external monitors and software dimming carry on, so
    /// their settings stay.
    fn brightness_keys(&mut self, cfg: &ShellConfig, p: &MandaraPalette, display: &SharedString, cx: &mut Context<Self>) -> AnyElement {
        let rows = self.display_rows(BRIGHTNESS_GROUPS, cfg, p, cx);
        page_section(section_head(t("Monitor brightness"), t("External monitors over DDC/CI, and how the brightness keys move them"), vec![], display.clone(), p), [rows])
    }

    // ── Night light ─────────────────────────────────────────────────────────

    fn night_light_section(
        &mut self,
        cfg: &ShellConfig,
        p: &MandaraPalette,
        display: &SharedString,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let s = st(cx);
        let support = s.support.unwrap_or_default();
        let night = s.night.clone();
        let clients = s.clients.clone().unwrap_or_default();
        let n = &cfg.night_light;
        let active = night
            .as_ref()
            .and_then(|v| v["active"].as_bool())
            .unwrap_or(false);
        let temp = night
            .as_ref()
            .and_then(|v| v["temperature"].as_u64())
            .unwrap_or(n.day_temperature as u64);
        let next = night
            .as_ref()
            .and_then(|v| v["next_change"].as_object().cloned());
        let paused = night
            .as_ref()
            .and_then(|v| v["paused"].as_str().map(str::to_string));
        let busy: Vec<String> = night
            .as_ref()
            .and_then(|v| serde_json::from_value(v["held_by_another_app"].clone()).ok())
            .unwrap_or_default();

        let status_text = if active {
            tf("Warm now · {kelvin} K", &[("kelvin", &temp)])
        } else {
            t("Not warming now").into()
        };
        let detail = match (&paused, &next) {
            (Some(why), _) => tf("Paused: {reason}", &[("reason", &tr(why))]),
            (None, Some(next)) => {
                let at = next
                    .get("at")
                    .and_then(|v| v.as_str())
                    .unwrap_or_default()
                    .to_string();
                if next
                    .get("to_night")
                    .and_then(|v| v.as_bool())
                    .unwrap_or(false)
                {
                    tf("Warms at {time}", &[("time", &at)])
                } else {
                    tf("Back to daylight at {time}", &[("time", &at)])
                }
            }
            (None, None) if !n.enabled => {
                t("Turn it on below, or toggle it from quick settings").into()
            }
            _ => String::new(),
        };
        let night_k = n.night_temperature.to_string();
        let header = card(p)
            .child(
                div()
                    .row()
                    .flex_wrap()
                    .items_center()
                    .gap(px(SPACE_12_PX))
                    .child(div().size(px(DIM_40_PX)).rounded_full().row().items_center().justify_center().bg(if active { p.warning_amber.with_alpha(ALPHA_20).hsla() } else { p.surface_container_high.hsla() }).child(icon("sunset", ICON_17_PX, if active { p.warning_amber } else { p.on_surface_variant })))
                    .child(div().flex_1().min_w(px(DIM_200_PX)).child(heading(status_text, detail, p)))
                    .child(button("night-toggle", "sunset", if active { t("Turn off for now") } else { t("Warm now") }, false, p).tooltip(tip(t("Until the schedule next changes"), p)).on_click(cx.listener(|_, _: &ClickEvent, _, cx| {
                        if let Some(task) = crate::perf::query(&["nightlight", "toggle"], cx) {
                            cx.spawn(async move |this, cx| {
                                let v = task.await.ok();
                                let _ = this.update(cx, |_, cx| {
                                    st(cx).night = v;
                                    cx.notify();
                                });
                            })
                            .detach();
                        }
                    })))
                    .child(button("night-preview", "play", t("Preview"), false, p).tooltip(tip(tf("Shows {kelvin} K for a few seconds", &[("kelvin", &night_k)]), p)).on_click({
                        let k = night_k.clone();
                        cx.listener(move |_, _: &ClickEvent, _, cx| {
                            if let Some(task) = crate::perf::query(&["nightlight", "preview", &k, PREVIEW_SECONDS], cx) {
                                task.detach();
                            }
                        })
                    })),
            )
            .when(!busy.is_empty(), |el| {
                el.child(div().row().items_center().gap(px(SPACE_8_PX)).child(icon("alert", ICON_14_PX, p.warning_amber)).child(div().flex_1().min_w_0().text_size(px(TEXT_12_PX)).text_color(p.on_surface_variant.hsla()).child(mandara_ui::bidi::paragraph(tf(
                    "{outputs} refused the warmer colours: another night-light app may hold them (wlsunset, gammastep, hyprsunset…), or the compositor or display driver doesn't allow it.",
                    &[("outputs", &mandara_i18n::list(&busy))],
                )))))
            });
        let body = match support {
            GammaSupport::Unsupported => card(p).child(heading(
                t("This compositor can't change screen colours"),
                t("Night light uses wlr-gamma-control, which MangoWM, Hyprland, Sway, scroll and dwl offer. Niri doesn't implement it yet; there, use its own settings or a tool built for it."),
                p,
            )),
            GammaSupport::NoDisplay => card(p).child(heading(t("No Wayland display"), t("Studio isn't running inside a Wayland session."), p)),
            _ => header,
        };
        // Rows: only the ones that apply to the chosen schedule.
        let rows = self.rows(
            registry::in_section(Section::Displays)
                .filter(|s| s.path.starts_with("/night_light/"))
                .filter(|s| match s.path {
                    "/night_light/start" | "/night_light/end" => n.schedule == NightSchedule::Fixed,
                    "/night_light/latitude" | "/night_light/longitude" => {
                        n.schedule == NightSchedule::Sun
                    }
                    _ => true,
                }),
            cfg,
            p,
            cx,
        );
        // Excluded apps: chips of the list plus running apps to add.
        let mut excl = div().row().flex_wrap().gap(px(SPACE_6_PX));
        for (k, app) in n.excluded_apps.iter().enumerate() {
            let app_c = app.clone();
            excl = excl.child(
                chip(
                    SharedString::from(format!("nl-ex-{k}")),
                    app.clone(),
                    true,
                    p,
                )
                .child(icon("close", ICON_11_PX, p.on_primary))
                .on_click(move |_, _, cx| {
                    let a = app_c.clone();
                    update_config(cx, move |c| c.night_light.excluded_apps.retain(|x| *x != a));
                }),
            );
        }
        for (k, app) in clients.iter().filter(|a| !n.excludes(a)).enumerate() {
            let a = app.clone();
            excl = excl.child(
                chip(
                    SharedString::from(format!("nl-add-{k}")),
                    format!("+ {app}"),
                    false,
                    p,
                )
                .on_click(move |_, _, cx| {
                    let a = a.clone();
                    update_config(cx, move |c| c.night_light.excluded_apps.push(a));
                }),
            );
        }
        if n.excluded_apps.is_empty() && clients.is_empty() {
            excl = excl.child(
                div()
                    .text_size(px(TEXT_12_PX))
                    .text_color(p.on_surface_variant.hsla())
                    .child(mandara_ui::bidi::paragraph(t("Open the app you want to exclude, then come back here"))),
            );
        }
        let exclusions = card(p)
            .child(heading(
                t("Pause for these apps"),
                t("While one of them is focused, colours stay true (photo and video editing)."),
                p,
            ))
            .child(excl);
        let supported = support != GammaSupport::Unsupported;
        page_section(
            section_head(
                t("Night light"),
                t("Warmer colours in the evening, on a schedule"),
                vec![],
                display.clone(),
                p,
            ),
            [body.into_any_element()]
                .into_iter()
                .chain(supported.then_some(rows))
                .chain(supported.then(|| exclusions.into_any_element())),
        )
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn shell_placement_keeps_outputs_without_mode_management() {
        let outputs = [
            mandara_core::OutputGeometry {
                name: "Virtual-0".into(),
                ..Default::default()
            },
            mandara_core::OutputGeometry {
                name: "Virtual-1".into(),
                ..Default::default()
            },
        ];
        assert_eq!(
            shell_output_names(&Err("unsupported".into()), &outputs),
            ["Virtual-0", "Virtual-1"]
        );
        assert!(shell_output_names(&Ok(Vec::new()), &outputs).is_empty());
    }

    fn out(name: &str, x: i32, y: i32, w: u32, h: u32, scale: f32) -> OutputConfig {
        OutputConfig {
            name: name.into(),
            x: Some(x),
            y: Some(y),
            width: Some(w),
            height: Some(h),
            scale: Some(scale),
            ..Default::default()
        }
    }

    #[test]
    fn logical_rects_follow_scale_and_rotation() {
        assert_eq!(
            logical_rect(&out("a", 10, 20, 3840, 2160, 1.5)),
            (10.0, 20.0, 2560.0, 1440.0)
        );
        let mut r = out("b", 0, 0, 1920, 1080, 1.0);
        r.transform = Some(Transform::Rotate270);
        assert_eq!(logical_rect(&r).2, 1080.0);
    }

    #[test]
    fn canvas_fits_and_centres() {
        let rects = [(0.0, 0.0, 2560.0, 1440.0), (2560.0, 0.0, 1920.0, 1080.0)];
        let (scale, ox, oy) = fit_canvas(&rects, 800.0, 240.0, 20.0);
        let right_edge = (4480.0 - ox) * scale;
        assert!(right_edge <= 780.0 + 0.01, "{right_edge}");
        assert!((0.0 - ox) * scale >= 19.99);
        assert!((0.0 - oy) * scale >= 19.99 && (1440.0 - oy) * scale <= 220.01);
    }

    #[test]
    fn dragging_snaps_to_neighbour_edges() {
        let others = [(0.0, 0.0, 2560.0, 1440.0)];
        // Dropped slightly off the right edge, a bit low: snaps flush + top-aligned.
        assert_eq!(
            snap(2590.0, 30.0, 1920.0, 1080.0, &others, SNAP_LOGICAL_PX),
            (2560.0, 0.0)
        );
        // Far away: unchanged.
        assert_eq!(
            snap(4000.0, 900.0, 1920.0, 1080.0, &others, SNAP_LOGICAL_PX),
            (4000.0, 900.0)
        );
        let mut d = vec![
            out("a", 300, -100, 1920, 1080, 1.0),
            out("b", 2220, 50, 1920, 1080, 1.0),
        ];
        normalize(&mut d);
        assert_eq!(
            (d[0].x, d[0].y, d[1].x, d[1].y),
            (Some(0), Some(0), Some(1920), Some(150))
        );
    }

    /// Every Displays setting is drawn in one of the page's sections.
    #[test]
    fn every_displays_row_has_a_section() {
        for s in registry::in_section(Section::Displays) {
            let n = [PROFILE_GROUPS, BRIGHTNESS_GROUPS]
                .iter()
                .filter(|g| g.contains(&s.group))
                .count()
                + usize::from(s.path.starts_with("/night_light/"));
            assert_eq!(n, 1, "{} ({}) is drawn {n} times", s.path, s.group);
        }
        const { assert!(MONITOR_GRID.max_w >= 1.5 * MONITOR_GRID.min_w + MONITOR_GRID.gap) };
        const { assert!(PROFILE_GRID.max_w >= 1.5 * PROFILE_GRID.min_w + PROFILE_GRID.gap) };
    }

    #[test]
    fn labels() {
        assert_eq!(rate_label(60_000), "60 Hz");
        assert_eq!(rate_label(143_912), "143.91 Hz");
        assert_eq!(rate_label(29_970), "29.97 Hz");
        assert_eq!(
            mode_label(&out("a", 0, 0, 3840, 2160, 1.5)),
            "3840×2160 · 150%"
        );
        for t in Transform::ALL {
            assert!(!transform_label(t).is_empty());
        }
    }
}

#[cfg(test)]
mod persistence_tests {
    use super::{DisplaysStudio, Instant, OutputConfig, ShellConfig, TestState, Testing, UNDO_REFRESH, t};
    #[test]
    fn saved_arrangements_do_not_require_compositor_management() {
        let mut config = mandara_config::ShellConfig::default();
        let off = super::persistence_help(&config);
        config
            .compositor
            .outputs
            .push(mandara_config::outputs::OutputConfig {
                name: "DP-1".into(),
                scale: Some(1.25),
                ..Default::default()
            });
        let saved = super::persistence_help(&config);
        assert_ne!(saved, off);
        config.compositor.manage = false;
        assert_eq!(super::persistence_help(&config), saved);
        config.compositor.outputs.clear();
        assert_eq!(super::persistence_help(&config), off);
    }
    #[test]
    fn leaving_the_page_forgets_how_the_last_change_went_but_not_a_pending_one() {
        let at = std::time::Instant::now();
        let mut state = DisplaysStudio { message: Some(("Kept".into(), false)), testing: Some(Testing::Until(at)), alive: true, ..Default::default() };
        state.left();
        assert!(state.message.is_none() && !state.alive);
        assert_eq!(state.testing, Some(Testing::Until(at)), "a change still being tested can be kept on the next visit");
    }
    /// A profile whose test was undone isn't the one a later test keeps.
    #[test]
    fn a_profile_is_forgotten_when_its_test_ends_without_keeping_it() {
        let testing = || DisplaysStudio { testing: Some(Testing::Reverting), trying: Some("desk".into()), ..Default::default() };
        for state in [TestState::Reverted, TestState::Idle] {
            let mut s = testing();
            s.heard(state, None);
            assert_eq!(s.trying, None);
        }
        let mut s = testing();
        s.reverted(Ok(true), None);
        assert_eq!(s.trying, None);
        let mut s = testing();
        s.dismissed(Ok(()));
        assert_eq!(s.trying, None);
        // Still counting after a Keep that failed: it can be kept again.
        let mut s = testing();
        s.kept(Err("busy".into()));
        s.heard(TestState::Counting, Some(std::time::Duration::from_secs(5)));
        assert_eq!(s.trying.as_deref(), Some("desk"));
    }
    #[test]
    fn live_refresh_retains_the_original_baseline_for_only_the_users_edits() {
        let before = vec![OutputConfig {
            name: "DP-1".into(),
            scale: Some(1.0),
            x: Some(0),
            ..Default::default()
        }];
        let mut state = DisplaysStudio::default();
        state.refresh_draft(before.clone());
        state.draft[0].scale = Some(1.25);
        let mut live = before.clone();
        live[0].x = Some(100);
        state.refresh_draft(live.clone());
        assert_eq!(state.baseline, before);
        assert_eq!(state.draft[0].x, Some(0));
        let mut old = ShellConfig::default();
        old.compositor.outputs = state.baseline;
        let mut draft = old.clone();
        draft.compositor.outputs = state.draft;
        let mut current = old.clone();
        current.compositor.outputs = live;
        let merged = mandara_config::patch::ConfigPatch::between(&old, &draft)
            .unwrap()
            .apply(&current)
            .unwrap();
        assert_eq!(merged.compositor.outputs[0].x, Some(100));
        assert_eq!(merged.compositor.outputs[0].scale, Some(1.25));
    }

    #[test]
    fn a_change_is_called_undone_only_once_it_is() {
        let asked = |state: &mut DisplaysStudio| state.heads_at = Some(Instant::now());
        let undone = Some((t("Reverted to the previous arrangement").to_string(), false));
        let mut state = DisplaysStudio::default();
        state.applied(Vec::new(), 0);
        asked(&mut state);
        let generation = state.generation;
        state.tick(Instant::now());
        assert_eq!((state.testing, state.message.clone()), (Some(Testing::Reverting), None), "time is up, no more");
        assert!(state.heads_due(Instant::now()) && !state.accepts(generation), "asked again, and nothing older counts");
        asked(&mut state);
        assert!(!state.heads_due(Instant::now()) && state.heads_due(Instant::now() + UNDO_REFRESH));
        state.heard(TestState::Reverting, None);
        assert_eq!((state.testing, state.message.clone()), (Some(Testing::Reverting), None));
        state.heard(TestState::Reverted, None);
        assert_eq!((state.testing, state.message.take()), (None, undone.clone()));
        state.heard(TestState::Reverted, None);
        assert_eq!(state.message, None, "said once");
        assert!(!state.heads_due(Instant::now() + UNDO_REFRESH), "and asked no more often than usual");

        // It gave up: Revert stays, and says so if it fails again.
        state.testing = Some(Testing::Reverting);
        state.heard(TestState::Failed, None);
        assert_eq!((state.testing, state.message.clone()), (Some(Testing::Failed), None));
        state.reverted(Err("no".into()), Some(Testing::Failed));
        assert_eq!((state.testing, state.message.take()), (Some(Testing::Failed), Some(("no".into(), true))));
        state.reverted(Ok(true), Some(Testing::Failed));
        assert_eq!((state.testing, state.message.take()), (None, Some((t("Reverted").into(), false))));
        // Or what is on the screens will do.
        state.testing = Some(Testing::Failed);
        state.dismissed(Err("no".into()));
        assert_eq!((state.testing, state.message.clone()), (Some(Testing::Failed), Some(("no".into(), true))));
        state.dismissed(Ok(()));
        assert_eq!((state.testing, state.message.take()), (None, None));

        // Kept a moment too late.
        state.applied(Vec::new(), 1);
        state.kept(Ok(false));
        assert_eq!((state.testing, state.message.clone()), (Some(Testing::Reverting), None));
        state.heard(TestState::Reverted, None);
        assert_eq!(state.message, undone);
        // Something else took its place.
        state.message = None;
        state.testing = Some(Testing::Reverting);
        state.heard(TestState::Idle, None);
        assert!(state.testing.is_none() && state.message.is_none());
    }

    /// Switched off mid-test: the arrangement and the monitors' brightness
    /// go, a late answer is dropped, and the change being tested can still
    /// be kept or undone.
    #[test]
    fn switching_the_plugin_off_keeps_only_what_other_sections_and_the_undo_need() {
        let mut state = DisplaysStudio { output_names: vec!["DP-1".into()], alive: true, ..Default::default() };
        state.refresh_draft(vec![OutputConfig { name: "DP-1".into(), ..Default::default() }]);
        state.applied(state.draft.clone(), 15);
        state.ddc_shown.insert("DP-1".into(), 40);
        let (asked, epoch) = (state.generation, state.ddc_epoch);
        assert!(state.accepts(asked));
        let state = state.released();
        assert!(!state.accepts(asked), "an arrangement read before the switch-off is dropped");
        assert_ne!(state.ddc_epoch, epoch, "and so is a monitor's late answer");
        assert!(state.draft.is_empty() && state.heads.is_none() && state.ddc.is_none() && state.ddc_shown.is_empty());
        assert!(state.testing.is_some(), "the countdown and its Revert stay");
        assert_eq!(state.output_names, ["DP-1"], "the shell's placement still lists the displays");
        assert!(state.alive, "the page's one loop is not started twice");
        assert!(state.heads_at.is_none(), "on again, the displays are read afresh");
    }

    #[test]
    fn a_delayed_countdown_probe_cannot_restore_a_completed_transaction() {
        let mut state = DisplaysStudio::default();
        let pending_probe = state.generation;
        state.begin_change();
        assert!(!state.accepts(pending_probe));
        let busy_probe = state.generation;
        state.finish_change();
        assert!(!state.accepts(pending_probe));
        assert!(!state.accepts(busy_probe));
        assert!(state.accepts(state.generation));
    }

    #[test]
    fn edits_during_apply_remain_unsubmitted_after_success_and_refresh() {
        let original = vec![OutputConfig {
            name: "DP-1".into(),
            scale: Some(1.0),
            x: Some(0),
            ..Default::default()
        }];
        let mut state = DisplaysStudio::default();
        state.refresh_draft(original);
        state.draft[0].scale = Some(1.25);
        let submitted = state.draft.clone();
        state.begin_change();
        state.draft[0].scale = Some(1.75);
        state.finish_change();
        state.applied(
            submitted.clone(),
            mandara_config::outputs::defaults::REVERT_SECONDS,
        );
        state.refresh_draft(submitted.clone());
        assert_eq!(state.baseline, submitted);
        assert_eq!(state.draft[0].scale, Some(1.75));
        assert_ne!(state.draft, state.baseline);
    }
}
