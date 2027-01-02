//! The Alt-Tab window switcher: a keyboard-driven overlay of open windows
//! in most-recently-used order, with live previews copied from each window
//! (`ext-image-copy-capture`) and app icons as a fallback.
//!
//! Driving it: the compositor binds Alt+Tab / Alt+Shift+Tab to
//! `mandara msg switcher next|prev` (Mandara's generated drop-in, see
//! [`bind_alt_tab`]). The first call opens the overlay with exclusive
//! keyboard focus, so it hears the modifier being released through
//! `wl_keyboard.modifiers` and switches then. Robust against the race
//! where Alt is released before the overlay maps: once the surface has the
//! keyboard and no modifier is held, it commits on its own. Tab / arrows /
//! Enter / Escape / clicks work inside the overlay as well, and
//! `switcher commit|cancel` finish it from scripts.
//!
//! Clicks follow [`crate::dismiss`]: a press anywhere on the panel hands the
//! gesture to the pointer (releasing Alt no longer switches, the click
//! decides), presses outside the panel cancel, and keyboard state that
//! arrives with MangoWM's leave/enter pair on a click is not a release.
//! Opened from inside the shell (launcher, hot corner), `next|prev` stay
//! open like `open`: no modifier is held there.

use std::collections::HashMap;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, AtomicU8, Ordering};
use std::time::{Duration, Instant};

use gpui::layer_shell::{Anchor, KeyboardInteractivity, Layer};
use gpui::{
    AnyWindowHandle, App, AppContext as _, ClickEvent, Context, FocusHandle, FontWeight, Global, ImageSource, InteractiveElement, IntoElement, KeyDownEvent, ModifiersChangedEvent, MouseButton, ObjectFit, ParentElement,
    Render, RenderImage, SharedString, StatefulInteractiveElement, Styled, StyledImage as _, Window, WindowHandle, div, img, prelude::FluentBuilder as _, px,
};
use mandara_config::workflow::{SwitcherConfig, SwitcherStyle};
use mandara_core::{FrameClock, LayerSurfaceSpec, SpringConfig, SpringValue, SurfaceRole, ToGpui};
use mandara_i18n::{t, tf, tk, tn};
use mandara_plugins::{ArgKind, ArgSpec, CommandSpec, PluginRegistry};
use mandara_services::toplevels::Toplevel;
use serde_json::json;

use crate::glass::ReadOn as _;
use crate::glass::Bodied as _;
use crate::bidi::Bidi as _;
use crate::fonts::{fonts, tabular_nums};
use crate::kit::text;
use crate::dismiss::{FocusSettle, Origin};
use crate::plugins::panel_fx::{elevation, readable, rim, wash, WASH_SOFT};
use crate::state::config;

pub mod groups;

/// Command owner: the Window switcher plugin (the window commands stay
/// with `crate::windows::OWNER`, which has no switch).
pub const OWNER: &str = crate::plugins::window_switcher::ID;
/// Preview aspect ratio (height / width).
const THUMB_ASPECT: f32 = 10.0 / 16.0;
/// Card padding, gap between cards and panel padding, logical px.
const CARD_PAD: f32 = 10.0;
const CARD_GAP: f32 = 12.0;
const PANEL_PAD: f32 = 18.0;
/// Header (count + focused title) height.
const HEADER_H: f32 = 30.0;
/// Caption row under a preview.
const CAPTION_H: f32 = 30.0;
const CAPTION_ICON_PX: f32 = 18.0;
/// App icon drawn when there's no preview.
const FALLBACK_ICON_PX: f32 = 64.0;
/// Compact style: tile and icon sizes.
const COMPACT_TILE: f32 = 76.0;
const COMPACT_ICON: f32 = 48.0;
/// Radii of the panel, cards and previews.
const PANEL_RADIUS: f32 = 28.0;
const CARD_RADIUS: f32 = 20.0;
const THUMB_RADIUS: f32 = 12.0;
/// Width of the selection ring.
const RING_PX: f32 = 2.5;
/// Selection: glow alpha and blur, fill alpha. A shadow reaches three times
/// its blur, so the glow has faded out where the panel's padding ends and
/// nothing cuts it.
const RING_GLOW_ALPHA: f32 = 0.35;
const RING_GLOW_BLUR: f32 = PANEL_PAD / 3.0;
const RING_FILL_ALPHA: f32 = 0.12;
/// Minimized windows are drawn faded.
const MINIMIZED_ALPHA: f32 = 0.7;
/// Bounds of the preview width setting, logical px.
const THUMB_W_RANGE: (f32, f32) = (120.0, 480.0);
/// Selection highlight spring (snappy, slightly under-damped).
const HIGHLIGHT_SPRING: SpringConfig = SpringConfig::new(520.0, 34.0, 1.0);
/// Panel scale-in spring.
const OPEN_SPRING: SpringConfig = SpringConfig::new(420.0, 30.0, 1.0);
/// Panel starts at this scale and grows to 1.
const OPEN_SCALE_FROM: f32 = 0.94;
/// After the overlay has the keyboard this long without ever seeing a
/// modifier held, the release happened before it mapped: commit. The held
/// state can arrive well after focus: through an input method (fcitx5) it
/// was measured at ~225 ms, so a shorter grace switched windows on a held
/// Alt+Tab without showing the switcher. Used while an input method runs,
/// and until the first check for one has finished.
const RELEASE_GRACE: Duration = Duration::from_millis(500);
/// The grace without an input method: the compositor sends the modifier
/// state together with keyboard focus, so a quick tap switches at once.
const RELEASE_GRACE_DIRECT: Duration = Duration::from_millis(120);
/// The pointer must travel this far (logical px) before hovering a card
/// takes the selection from the keyboard.
const HOVER_TRAVEL: f32 = 12.0;
/// A new Alt+Tab this soon after a switch counts the window it switched
/// to as the most recent, even before the compositor reports it.
const RECENT_SWITCH: Duration = Duration::from_millis(1500);
/// Input method daemons whose key routing delays the modifier state.
const INPUT_METHODS: [&str; 8] = ["fcitx5", "fcitx", "ibus-daemon", "kime", "uim-xim", "scim", "hime", "gcin"];
/// Demo mode closes by itself after this long (never commits).
const DEMO_TIMEOUT: Duration = Duration::from_millis(2600);
/// Demo mode steps the selection this often.
const DEMO_STEP: Duration = Duration::from_millis(700);
/// Scrim behind the panel.
const SCRIM_ALPHA: f32 = 0.28;
/// Screen side margin, logical px.
const SCREEN_MARGIN: f32 = 48.0;
/// Previews are captured at most this many physical pixels wide.
const THUMB_MAX_PHYSICAL_W: f32 = 640.0;
/// Grouped view: narrowest content, so a section's label and output name
/// stay readable above a single compact tile.
const GROUPED_MIN_W: f32 = 280.0;
/// Grouped view: the focused workspace's dot, the gap between a header's
/// parts, the shortest hairline and its strength.
const FOCUS_DOT_PX: f32 = 6.0;
const SECTION_HEADER_GAP: f32 = 8.0;
const HAIRLINE_MIN_W: f32 = 16.0;
const HAIRLINE_ALPHA: f32 = 0.1;
/// Grouped content taller than the screen scrolls to keep the selection in view.
const SCROLL_SPRING: SpringConfig = SpringConfig::new(420.0, 38.0, 1.0);

thread_local! {
    /// Output scale last seen by the overlay (previews are captured at it).
    static LAST_SCALE: std::cell::Cell<f32> = const { std::cell::Cell::new(DEFAULT_SCALE) };
}
/// Scale assumed before the overlay first rendered.
const DEFAULT_SCALE: f32 = 2.0;

/// Previews by window id, kept between openings (refreshed on each).
#[derive(Default)]
struct Thumbs {
    images: HashMap<u64, Arc<RenderImage>>,
    /// Bumped by [`Thumbs::release`]: a capture started before it is stale.
    generation: u64,
    /// The running capture batch's stop flag (its producer checks it
    /// before each window).
    batch: Option<Arc<AtomicBool>>,
}
impl Global for Thumbs {}

impl Thumbs {
    fn retain_live(&mut self, live: &[Toplevel]) {
        self.images.retain(|id, _| live.iter().any(|window| window.id == *id));
    }

    /// Drops every preview (and the map's storage) and makes captures
    /// still on their way stale.
    fn release(&mut self) {
        self.images = HashMap::new();
        self.generation = self.generation.wrapping_add(1);
        self.stop_batch();
    }

    /// Stops the batch still capturing (a newer one replaces it) and
    /// returns the stop flag of the next one.
    fn start_batch(&mut self) -> Arc<AtomicBool> {
        self.stop_batch();
        let flag = Arc::new(AtomicBool::new(false));
        self.batch = Some(flag.clone());
        flag
    }

    /// Tells the running batch, if any, to start no further capture.
    fn stop_batch(&mut self) {
        if let Some(flag) = self.batch.take() {
            flag.store(true, Ordering::Release);
        }
    }

    /// Keeps `image` from a capture started at `generation`; a stale one
    /// (released since) is dropped. Whether it was kept.
    fn keep(&mut self, generation: u64, id: u64, image: Arc<RenderImage>) -> bool {
        if generation != self.generation {
            return false;
        }
        self.images.insert(id, image);
        true
    }

    /// The preview of window `id`, shared (no copy of the map or pixels).
    fn preview(&self, id: u64) -> Option<Arc<RenderImage>> {
        self.images.get(&id).cloned()
    }
}

/// Release closed-window previews on native window-list events, even while hidden.
pub(crate) fn retain_previews(live: &[Toplevel], cx: &mut App) {
    // Once the compositor reports the switched-to window as focused, the
    // order needs no more correcting (a later click must win).
    // Only a focus change counts: a title update that still reports the
    // old active window says nothing about the switches since.
    if cx.has_global::<Switcher>() {
        cx.global_mut::<Switcher>().native_update(live.iter().find(|w| w.activated).map(|w| w.id));
    }
    if cx.has_global::<Thumbs>() {
        cx.global_mut::<Thumbs>().retain_live(live);
    }
}

#[derive(Default)]
struct Switcher {
    handle: Option<WindowHandle<SwitcherView>>,
    /// Recent switches the compositor may not have reported yet, oldest
    /// first: (from the window then most recent, to the window chosen, when).
    switches: Vec<(u64, u64, Instant)>,
    /// The active window in the last native window list.
    active: Option<u64>,
}
impl Global for Switcher {}

impl Switcher {
    /// Learns the native active window before the first switch is recorded,
    /// so the first native update after it can tell a focus change from a
    /// title change.
    fn seed_active(&mut self, active: Option<u64>) {
        if self.active.is_none() {
            self.active = active;
        }
    }

    /// Records a committed switch for replay until the compositor reports it.
    fn record_switch(&mut self, from: u64, to: u64, now: Instant) {
        // Already reported active with nothing pending: nothing to correct
        // (and no later focus change would clear it). Pending switches
        // expire after RECENT_SWITCH, so a chain back to the active
        // window is still replayed.
        if self.active != Some(to) || !self.switches.is_empty() {
            self.switches.push((from, to, now));
            if self.switches.len() > SWITCH_HISTORY {
                self.switches.remove(0);
            }
        }
    }

    /// A native window-list update reporting `active` as focused.
    fn native_update(&mut self, active: Option<u64>) {
        acknowledge_switches(&mut self.switches, &mut self.active, active);
    }
}

/// Whether an input method runs: unknown until checked, then no / yes.
static INPUT_METHOD: AtomicU8 = AtomicU8::new(INPUT_METHOD_UNKNOWN);
const INPUT_METHOD_UNKNOWN: u8 = 0;
const INPUT_METHOD_NONE: u8 = 1;
const INPUT_METHOD_FOUND: u8 = 2;
/// A check is in flight (checks are coalesced).
static INPUT_METHOD_CHECKING: AtomicBool = AtomicBool::new(false);
/// When the last check started: checks run at most this often.
static INPUT_METHOD_CHECKED: std::sync::Mutex<Option<Instant>> = std::sync::Mutex::new(None);
const INPUT_METHOD_RECHECK: Duration = Duration::from_secs(30);

/// The release grace for the next opening: short only once a check found
/// no input method.
fn release_grace() -> Duration {
    if INPUT_METHOD.load(Ordering::Relaxed) == INPUT_METHOD_NONE { RELEASE_GRACE_DIRECT } else { RELEASE_GRACE }
}

/// Whether the environment or a running process names an input method.
fn names_input_method(env: impl IntoIterator<Item = (String, String)>, processes: impl IntoIterator<Item = String>) -> bool {
    const KEYS: [&str; 6] = ["XMODIFIERS", "GTK_IM_MODULE", "QT_IM_MODULE", "SDL_IM_MODULE", "GLFW_IM_MODULE", "INPUT_METHOD"];
    let configured = env.into_iter().any(|(key, value)| {
        let value = value.trim();
        KEYS.contains(&key.as_str()) && !value.is_empty() && !value.eq_ignore_ascii_case("none") && !value.eq_ignore_ascii_case("@im=none") && !value.eq_ignore_ascii_case("simple")
    });
    configured || processes.into_iter().any(|comm| INPUT_METHODS.contains(&comm.trim()))
}

/// Checks for an input method off the UI thread (the result applies from
/// the next opening, so one started after the shell is noticed too).
fn refresh_input_method(cx: &mut App) {
    {
        let Ok(mut checked) = INPUT_METHOD_CHECKED.lock() else { return };
        let now = Instant::now();
        if checked.is_some_and(|t| now.saturating_duration_since(t) < INPUT_METHOD_RECHECK) {
            return;
        }
        if INPUT_METHOD_CHECKING.swap(true, Ordering::AcqRel) {
            return;
        }
        *checked = Some(now);
    }
    cx.spawn(async move |_| {
        let found = mandara_services::runtime::unblock(|| {
            let processes = std::fs::read_dir("/proc").into_iter().flatten().flatten().filter(|e| e.file_name().as_encoded_bytes().iter().all(u8::is_ascii_digit)).filter_map(|e| std::fs::read_to_string(e.path().join("comm")).ok());
            // `vars_os`: a variable that isn't UTF-8 must not panic the check.
            let env = std::env::vars_os().map(|(k, v)| (k.to_string_lossy().into_owned(), v.to_string_lossy().into_owned()));
            names_input_method(env, processes)
        })
        .await;
        INPUT_METHOD.store(if found { INPUT_METHOD_FOUND } else { INPUT_METHOD_NONE }, Ordering::Relaxed);
        INPUT_METHOD_CHECKING.store(false, Ordering::Release);
    })
    .detach();
}

/// Drops the switches a focus change to `active` reports: that one and
/// every older one (newer ones may not be reported yet). An unchanged
/// active window, such as a title update, acknowledges nothing.
fn acknowledge_switches(switches: &mut Vec<(u64, u64, Instant)>, seen: &mut Option<u64>, active: Option<u64>) {
    if *seen == active {
        return;
    }
    *seen = active;
    // The oldest switch to that window: a late report of an earlier
    // activation must not acknowledge the switches after it (A → B → A → B
    // reporting the first B). Later ones expire or replay as no-ops.
    if let Some(i) = switches.iter().position(|&(_, to, _)| Some(to) == active) {
        switches.drain(..=i);
    }
}

/// At most this many unreported switches are replayed.
const SWITCH_HISTORY: usize = 8;

/// Replays recent switches the compositor has not reported yet, oldest
/// first, so each one's window counts as most recent: `list` may still
/// start with the window a switch left. A switch already reported (its
/// window is first) is skipped; once `list` starts with a window no switch
/// expects, focus moved elsewhere and the compositor wins.
///
/// A switch expires with the newer ones that start where it ended: A → C
/// then C → A keeps both while C → A is recent, so C stays second.
fn put_recent_switches_first(list: &mut [Toplevel], switches: &[(u64, u64, Instant)], now: Instant) {
    let Some(mut start) = switches.iter().position(|&(_, _, at)| now.saturating_duration_since(at) <= RECENT_SWITCH) else { return };
    while start > 0 && switches[start - 1].1 == switches[start].0 {
        start -= 1;
    }
    for &(from, to, _) in &switches[start..] {
        match list.first().map(|t| t.id) {
            Some(first) if first == to => continue,
            Some(first) if first == from => {
                if let Some(i) = list.iter().position(|t| t.id == to) {
                    list[..=i].rotate_right(1);
                }
            }
            _ => return,
        }
    }
}

/// How the overlay was opened.
#[derive(Copy, Clone, Debug, PartialEq, Eq)]
pub enum Mode {
    /// From a held-modifier bind: releasing it switches.
    Hold,
    /// Stays open until Enter, a click or `switcher commit`.
    Sticky,
    /// Screenshot / test mode: no keyboard grab, never switches, closes itself.
    Demo,
}

/// Windows the switcher lists, in order, under `cfg`.
pub fn candidates(list: &[Toplevel], cfg: &SwitcherConfig, hub: &crate::hub::Hub) -> Vec<Toplevel> {
    let focused_output = list.iter().find(|t| t.activated).and_then(|t| t.outputs.first().cloned());
    let mut seen_apps: Vec<String> = Vec::new();
    list.iter()
        .filter(|t| !crate::windows::is_shell(&t.app_id))
        .filter(|t| cfg.include_minimized || !t.minimized)
        .filter(|t| cfg.all_outputs || focused_output.as_ref().is_none_or(|o| t.outputs.is_empty() || t.outputs.contains(o)))
        .filter(|t| !cfg.current_workspace || on_current_workspace(t, hub))
        .filter(|t| {
            if !cfg.group_by_app {
                return true;
            }
            let fresh = !seen_apps.contains(&t.app_id);
            seen_apps.push(t.app_id.clone());
            fresh
        })
        .cloned()
        .collect()
}

/// Whether a window is on its monitor's active workspace / tags, by the
/// compositor's own client list (unknown windows count as visible).
fn on_current_workspace(t: &Toplevel, hub: &crate::hub::Hub) -> bool {
    hub.clients.iter().find(|c| c.app_id == t.app_id && c.title == t.title).is_none_or(|c| client_visible(c, hub))
}

/// Whether a compositor client is on an active workspace / tag of its
/// monitor (clients without tags, or on unknown monitors, count as visible).
pub fn client_visible(client: &mandara_compositor::ClientInfo, hub: &crate::hub::Hub) -> bool {
    let Some(model) = hub.navigation.get(&client.monitor) else { return true };
    client.tags.is_empty() || model.contains_active(&client.tags)
}

/// Initial selection: the previous window going forward, the oldest going back.
pub fn initial_selection(count: usize, forward: bool) -> usize {
    match (count, forward) {
        (0, _) => 0,
        (1, _) => 0,
        (_, true) => 1,
        (n, false) => n - 1,
    }
}

/// The mode `next|prev` open in: a held-modifier gesture only when the
/// command came from outside the shell (a compositor keybind or a script).
pub fn mode_for(origin: Origin) -> Mode {
    match origin {
        Origin::External => Mode::Hold,
        Origin::InProcess => Mode::Sticky,
    }
}

/// What the hold gesture wants after an event.
#[derive(Copy, Clone, Debug, PartialEq, Eq)]
pub enum HoldVerdict {
    /// Nothing to do yet.
    Wait,
    /// Look again after this long (a release inside a focus-change window).
    Recheck(Duration),
    /// The modifier was let go: switch.
    Commit,
}

/// Hold-mode release detection, free of GPUI so it can be tested.
///
/// A release commits, except: keyboard state arriving within
/// [`crate::dismiss::DEACTIVATE_SETTLE`] of a focus change is re-checked
/// once that settles (MangoWM's leave/enter on a click carries it), and once
/// the pointer has pressed on the panel the click decides instead.
#[derive(Copy, Clone, Debug)]
pub struct HoldGesture {
    /// How long to wait for a held modifier after first getting the keyboard.
    grace: Duration,
    /// A switching modifier was seen held since opening.
    saw_held: bool,
    /// The first held modifier came after a finished tap: a new Alt+Tab.
    repressed: bool,
    /// When the surface first got the keyboard.
    focused_at: Option<Instant>,
    focus: FocusSettle,
    /// The pointer pressed on the panel: releases no longer switch.
    pointer_owned: bool,
}

impl Default for HoldGesture {
    fn default() -> Self {
        Self::with_grace(RELEASE_GRACE)
    }
}

impl HoldGesture {
    /// A gesture that waits `grace` for a held modifier after first focus.
    pub fn with_grace(grace: Duration) -> Self {
        Self { grace, saw_held: false, repressed: false, focused_at: None, focus: FocusSettle::default(), pointer_owned: false }
    }

    /// The surface's keyboard focus changed. The first enter is the
    /// overlay mapping, not a click's leave/enter pair: its modifier state
    /// is trusted at once.
    pub fn focus_changed(&mut self, active: bool, now: Instant) {
        if active && self.focused_at.is_none() {
            self.focused_at = Some(now);
            return;
        }
        self.focus.changed(now);
    }

    /// Whether the gesture was a tap that is only waiting out its grace:
    /// nothing held for three quarters of it with the keyboard (well past
    /// the ~225 ms an input method was measured to delay the state). Another Alt+Tab then
    /// starts a new switch instead of moving this selection.
    pub fn tapped(&self, now: Instant) -> bool {
        !self.saw_held && !self.pointer_owned && self.focus.remaining(now).is_none() && self.focused_at.is_some_and(|t| now.saturating_duration_since(t) >= self.grace * 3 / 4)
    }

    /// Whether another Alt+Tab now begins a new switch: this one was a
    /// tap, or Alt went down again after it.
    pub fn restarts(&self, now: Instant) -> bool {
        self.repressed || self.tapped(now)
    }

    /// A button went down on the panel.
    pub fn pointer_pressed(&mut self) {
        self.pointer_owned = true;
    }

    /// Current modifier state (from an event or a frame); `held` is whether
    /// a switching modifier is down.
    pub fn update(&mut self, held: bool, now: Instant) -> HoldVerdict {
        if held {
            if !self.saw_held && self.tapped(now) {
                self.repressed = true;
            }
            self.saw_held = true;
            return HoldVerdict::Wait;
        }
        if self.pointer_owned {
            return HoldVerdict::Wait;
        }
        if let Some(left) = self.focus.remaining(now) {
            return HoldVerdict::Recheck(left);
        }
        if self.saw_held {
            return HoldVerdict::Commit;
        }
        // Released before the overlay had the keyboard: commit once it has
        // had it a moment with nothing held.
        match self.focused_at.map(|t| now.saturating_duration_since(t)) {
            Some(had) if had >= self.grace => HoldVerdict::Commit,
            Some(had) => HoldVerdict::Recheck(self.grace - had),
            None => HoldVerdict::Wait,
        }
    }
}

pub struct SwitcherView {
    focus: FocusHandle,
    mode: Mode,
    list: Vec<Toplevel>,
    selected: usize,
    /// Group by workspace: `list` in one labelled section per workspace
    /// (grouped once at opening); empty for the flat view.
    sections: Vec<groups::Section>,
    /// The window you were on when it opened (grouping moves it from the
    /// front of `list`).
    from: Option<u64>,
    /// Grouped content scrolled up this far (taller than the screen).
    scroll: SpringValue<f32>,
    /// The first frame placed the scroll without animating it.
    scroll_placed: bool,
    /// Hold-mode release detection.
    hold: HoldGesture,
    /// A pending re-check of the hold gesture.
    recheck: Option<gpui::Task<()>>,
    /// Pointer position when it first reported, and whether it has moved
    /// since: a cursor resting where a card maps must not pick that card.
    pointer_origin: Option<gpui::Point<gpui::Pixels>>,
    pointer_moved: bool,
    /// The card under the pointer, selected once the pointer travelled.
    hovered: Option<usize>,
    closing: bool,
    /// Close without the outro (a hold-mode switch: the window you chose
    /// should not wait for an animation).
    snap_close: bool,
    /// Focus is handed over only once the exclusive overlay is gone.
    committed: Option<u64>,
    open: SpringValue<f32>,
    hx: SpringValue<f32>,
    hy: SpringValue<f32>,
    clock: FrameClock,
}

impl SwitcherView {
    /// Track the hold gesture and defer committed window activation until the exclusive overlay is released.
    fn new(mode: Mode, opening: Opening, window: &mut Window, cx: &mut Context<Self>) -> Self {
        let Opening { list, selected, sections, from, recency: _ } = opening;
        cx.on_release(|this: &mut Self, cx| {
            if let Some(id) = this.committed.take() {
                crate::windows::activate(id, cx);
            }
        }).detach();
        let focus = cx.focus_handle();
        if mode != Mode::Demo {
            focus.focus(window, cx);
        }
        cx.observe_window_activation(window, |this: &mut Self, window, cx| {
            this.hold.focus_changed(window.is_window_active(), Instant::now());
            let held = holding(&window.modifiers());
            this.judge(held, cx);
        })
        .detach();
        if mode == Mode::Demo {
            cx.spawn(async move |this, cx| {
                let started = Instant::now();
                while started.elapsed() < DEMO_TIMEOUT {
                    cx.background_executor().timer(DEMO_STEP).await;
                    if this.update(cx, |this, cx| this.step(1, cx)).is_err() {
                        return;
                    }
                }
                let _ = this.update(cx, |this, cx| this.cancel(cx));
            })
            .detach();
        }
        Self {
            focus,
            mode,
            list,
            selected,
            sections,
            from,
            scroll: SpringValue::new(0.0, SCROLL_SPRING),
            scroll_placed: false,
            hold: HoldGesture::with_grace(release_grace()),
            recheck: None,
            pointer_origin: None,
            pointer_moved: false,
            hovered: None,
            closing: false,
            snap_close: false,
            committed: None,
            open: SpringValue::new(0.0, OPEN_SPRING),
            hx: SpringValue::new(0.0, HIGHLIGHT_SPRING),
            hy: SpringValue::new(0.0, HIGHLIGHT_SPRING),
            clock: FrameClock::new(),
        }
    }

    /// Feeds the modifier state to the hold gesture and acts on its verdict.
    fn judge(&mut self, held: bool, cx: &mut Context<Self>) {
        if self.mode != Mode::Hold || self.closing {
            return;
        }
        let verdict = self.hold.update(held, Instant::now());
        tracing::trace!(target: "mandara::switcher", held, ?verdict, hold = ?self.hold, "hold check");
        match verdict {
            HoldVerdict::Wait => {}
            HoldVerdict::Commit => {
                if release_commits(cx) {
                    self.commit(cx);
                }
            }
            HoldVerdict::Recheck(after) => {
                self.recheck = Some(cx.spawn(async move |this, cx| {
                    cx.background_executor().timer(after).await;
                    let _ = this.update(cx, |this, cx| {
                        this.recheck = None;
                        // Re-render: `render` reads the live modifiers.
                        cx.notify();
                    });
                }));
            }
        }
    }

    /// The pointer moved to `at`; hover only selects once it travelled
    /// [`HOVER_TRAVEL`] (a nudged mouse must not override the keyboard).
    /// The hover callback does not fire again for a card the pointer is
    /// already over, so the card it is on is selected when travel first
    /// qualifies.
    fn pointer_at(&mut self, at: gpui::Point<gpui::Pixels>, cx: &mut Context<Self>) {
        if !self.takes_input() {
            return;
        }
        match self.pointer_origin {
            None => self.pointer_origin = Some(at),
            Some(origin) if !self.pointer_moved && travelled(origin, at) => {
                self.pointer_moved = true;
                if self.mode != Mode::Demo
                    && let Some(i) = self.hovered.filter(|&i| i < self.list.len())
                {
                    self.selected = i;
                    cx.notify();
                }
            }
            Some(_) => {}
        }
    }

    fn step(&mut self, delta: isize, cx: &mut Context<Self>) {
        let n = self.list.len();
        if n > 0 && !self.closing {
            self.selected = stepped(self.selected, delta, n);
            cx.notify();
        }
    }

    /// Closes before handing focus back: the exclusive keyboard grab can
    /// prevent activation from taking effect during the outro.
    fn commit(&mut self, cx: &mut Context<Self>) {
        if self.closing {
            return;
        }
        if self.mode != Mode::Demo
            && let Some(t) = self.list.get(self.selected)
        {
            self.committed = Some(t.id);
            // Flat, the list starts with the window you were on; grouping
            // reorders it, so the grouped view remembers it.
            let from = if self.sections.is_empty() { self.list.first().map(|f| f.id) } else { self.from }.unwrap_or(t.id);
            cx.default_global::<Switcher>().record_switch(from, t.id, Instant::now());
        }
        self.closing = true;
        self.snap_close = self.mode == Mode::Hold;
        cx.notify();
    }

    /// Ends this switch right now (a new Alt+Tab arrived while it was
    /// finishing or waiting out a tap): commits a pending tap, activates
    /// the chosen window and removes the overlay.
    fn finish_now(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if !self.closing {
            self.commit(cx);
        }
        // The exclusive overlay goes first: its keyboard grab can block
        // the activation.
        window.remove_window();
        if let Some(id) = self.committed.take() {
            crate::windows::activate(id, cx);
        }
    }

    fn cancel(&mut self, cx: &mut Context<Self>) {
        self.closing = true;
        cx.notify();
    }

    /// A press on the scrim cancels, unless the switcher is already closing.
    fn pressed_outside(&mut self, cx: &mut Context<Self>) {
        if self.takes_input() {
            self.cancel(cx);
        }
    }

    /// Whether input still acts: not once the switcher is closing (a switch
    /// was made, it was cancelled or its plugin was switched off). The outro
    /// only animates.
    fn takes_input(&self) -> bool {
        !self.closing
    }

    fn on_key(&mut self, e: &KeyDownEvent, cx: &mut Context<Self>) {
        let k = &e.keystroke;
        let Some(act) = key_act(&k.key, k.modifiers.shift, self.takes_input(), self.mirrored()) else { return };
        match act {
            KeyAct::Step(delta) => self.step(delta, cx),
            KeyAct::First => {
                self.selected = 0;
                cx.notify();
            }
            KeyAct::Last => {
                self.selected = self.list.len().saturating_sub(1);
                cx.notify();
            }
            KeyAct::Commit => self.commit(cx),
            KeyAct::Cancel => self.cancel(cx),
            // Close the selected window without leaving the switcher.
            KeyAct::CloseWindow => {
                if let Some(t) = self.list.get(self.selected) {
                    crate::windows::close(t.id, cx);
                    self.list.remove(self.selected);
                    groups::remove(&mut self.sections, self.selected);
                    // Indices shifted: the next hover event says which card is under the pointer.
                    self.hovered = None;
                    self.selected = self.selected.min(self.list.len().saturating_sub(1));
                    if self.list.is_empty() {
                        self.cancel(cx);
                    }
                    cx.notify();
                }
            }
        }
    }

    fn on_modifiers(&mut self, e: &ModifiersChangedEvent, cx: &mut Context<Self>) {
        self.judge(holding(&e.modifiers), cx);
    }

    /// The grouped view lays each section's windows out in reading order:
    /// right to left in Arabic, Persian and Urdu, where Left then means next.
    fn mirrored(&self) -> bool {
        !self.sections.is_empty() && crate::bidi::rtl()
    }
}

/// What the switcher opens with: its windows in order, the one selected,
/// and, grouped by workspace, their sections and the window you were on.
struct Opening {
    list: Vec<Toplevel>,
    selected: usize,
    sections: Vec<groups::Section>,
    from: Option<u64>,
    /// Grouped: the windows' ids most recent first, for [`capture_order`]
    /// (empty when flat, where `list` already is in that order).
    recency: Vec<u64>,
}

/// Opens on `list` (most recent first), grouped by workspace when `grouped`
/// gives where windows are (and whether "This workspace only" is on). The
/// first pick is by recency, as Alt+Tab always was: the previous window
/// going forward, the oldest going back, wherever grouping puts it.
fn open_with(mut list: Vec<Toplevel>, forward: bool, grouped: Option<(&groups::Places, bool)>) -> Opening {
    let from = list.first().map(|t| t.id);
    let picked = list.get(initial_selection(list.len(), forward)).map(|t| t.id);
    let recency = if grouped.is_some() { list.iter().map(|t| t.id).collect() } else { Vec::new() };
    let sections = grouped.map(|(places, only_current)| groups::group(&mut list, places, only_current)).unwrap_or_default();
    let selected = picked.and_then(|id| list.iter().position(|t| t.id == id)).unwrap_or(0);
    Opening { list, selected, sections, from, recency }
}

/// The order previews are copied in, as indices into `list`: most recent
/// first whatever order the view shows, so the window Alt+Tab picks (the
/// previous one) and those after it arrive first. `recency` is the ids
/// most recent first; empty, `list` already is in that order.
fn capture_order(list: &[Toplevel], recency: &[u64]) -> Vec<usize> {
    let mut order: Vec<usize> = (0..list.len()).collect();
    if !recency.is_empty() {
        order.sort_by_cached_key(|&i| recency.iter().position(|&id| id == list[i].id).unwrap_or(usize::MAX));
    }
    order
}

/// The selection `delta` windows on from `selected` among `count`, wrapping:
/// one window at a time through the list, so across sections in order.
fn stepped(selected: usize, delta: isize, count: usize) -> usize {
    (selected as isize + delta).rem_euclid(count.max(1) as isize) as usize
}

/// What a key does in the switcher.
#[derive(Copy, Clone, Debug, PartialEq, Eq)]
enum KeyAct {
    Step(isize),
    First,
    Last,
    Commit,
    Cancel,
    /// Asks the compositor to close the selected window.
    CloseWindow,
}

/// What `key` does, or nothing; nothing at all once the switcher no longer
/// `takes_input` (see [`SwitcherView::takes_input`]). `mirrored`: cards run
/// right to left (see [`SwitcherView::mirrored`]), so Left and Right swap.
fn key_act(key: &str, shift: bool, takes_input: bool, mirrored: bool) -> Option<KeyAct> {
    if !takes_input {
        return None;
    }
    let key = match (mirrored, key) {
        (true, "left") => "right",
        (true, "right") => "left",
        (true, "h") => "l",
        (true, "l") => "h",
        _ => key,
    };
    Some(match key {
        "tab" if shift => KeyAct::Step(-1),
        "tab" | "right" | "down" | "l" | "j" => KeyAct::Step(1),
        "left" | "up" | "h" | "k" => KeyAct::Step(-1),
        "home" => KeyAct::First,
        "end" => KeyAct::Last,
        "enter" | "space" => KeyAct::Commit,
        "escape" => KeyAct::Cancel,
        "q" | "w" => KeyAct::CloseWindow,
        _ => return None,
    })
}

/// A switching modifier (not Shift, which only reverses) is down.
fn holding(m: &gpui::Modifiers) -> bool {
    m.alt || m.control || m.platform
}

/// Whether the pointer went at least [`HOVER_TRAVEL`] from `origin`.
fn travelled(origin: gpui::Point<gpui::Pixels>, at: gpui::Point<gpui::Pixels>) -> bool {
    let (dx, dy) = (f32::from(at.x - origin.x), f32::from(at.y - origin.y));
    dx * dx + dy * dy >= HOVER_TRAVEL * HOVER_TRAVEL
}

fn release_commits(cx: &App) -> bool {
    config(cx).read(cx).get().switcher.release_commits
}

/// Decodes RGBA into a GPUI image (BGRA).
pub(crate) fn render_image(mut rgba: image::RgbaImage) -> Arc<RenderImage> {
    for px in rgba.as_chunks_mut::<4>().0 {
        px.swap(0, 2);
    }
    Arc::new(RenderImage::new(smallvec::smallvec![image::Frame::new(rgba)]))
}

/// Copies fresh previews of `list` in the background; each lands in
/// [`Thumbs`] and re-renders the overlay. Switching the plugin off stops
/// the batch before its next window, and captures finishing after the
/// previews were released are dropped; a newer batch replaces this one.
fn capture_previews(list: &[Toplevel], order: &[usize], scale: f32, cursor: bool, cx: &mut App) {
    let thumbs = cx.default_global::<Thumbs>();
    let (generation, stop) = (thumbs.generation, thumbs.start_batch());
    let targets: Vec<mandara_services::window_capture::Target> = order.iter().map(|&i| mandara_services::window_capture::Target { app_id: list[i].app_id.clone(), title: list[i].title.clone() }).collect();
    let ids: Vec<u64> = order.iter().map(|&i| list[i].id).collect();
    let w = (config(cx).read(cx).get().switcher.thumbnail_width * scale).min(THUMB_MAX_PHYSICAL_W).round() as u32;
    let max = (w, (w as f32 * THUMB_ASPECT * 2.0).round() as u32);
    let (tx, rx) = async_channel::unbounded::<(u64, Arc<RenderImage>)>();
    std::thread::Builder::new()
        .name("mandara-switcher-previews".into())
        .spawn(move || {
            // Nobody listening (the overlay's receiver stopped): stop.
            let result = mandara_services::window_capture::capture_windows(&targets, max, cursor, &stop, |i, img| {
                !tx.is_closed() && tx.send_blocking((ids[i], render_image(img))).is_ok()
            });
            if let Err(err) = result {
                tracing::debug!("switcher previews: {err:#}");
            }
        })
        .ok();
    cx.spawn(async move |cx| {
        while let Ok((id, image)) = rx.recv().await {
            let current = cx.update(|cx| {
                // Switched off since: keep nothing, and stop listening.
                if crate::plugins::lifecycle::off_reason(OWNER, cx).is_some() {
                    return false;
                }
                let live = crate::windows::windows(cx).is_some_and(|windows| windows.read(cx).list().iter().any(|window| window.id == id));
                if !live { return true; }
                if !cx.default_global::<Thumbs>().keep(generation, id, image) {
                    return false;
                }
                if let Some(h) = cx.try_global::<Switcher>().and_then(|s| s.handle) {
                    let _ = h.update(cx, |_, _, cx| cx.notify());
                }
                true
            });
            if !current {
                break;
            }
        }
    })
    .detach();
}

fn is_open(cx: &App) -> bool {
    cx.try_global::<Switcher>().and_then(|s| s.handle).is_some_and(|h| cx.windows().iter().any(|w: &AnyWindowHandle| w.window_id() == h.window_id()))
}

fn surface(mode: Mode, cx: &App) -> gpui::WindowOptions {
    let (display, (w, h)) = crate::outputs::overlay_target(cx);
    let keyboard = if mode == Mode::Demo { KeyboardInteractivity::None } else { KeyboardInteractivity::Exclusive };
    let mut spec = LayerSurfaceSpec::overlay(SurfaceRole::Switcher, gpui::size(px(w), px(h)), display).with_keyboard(keyboard);
    spec.layer = Layer::Overlay;
    spec.anchor = Anchor::TOP | Anchor::BOTTOM | Anchor::LEFT | Anchor::RIGHT;
    spec.window_options()
}

/// Closes an open switcher and drops the previews and switch history kept
/// between openings (the Window switcher plugin was switched off).
pub fn stop(cx: &mut App) {
    if is_open(cx) {
        let _ = with_view(cx, |v, cx| v.cancel(cx));
    }
    if cx.has_global::<Thumbs>() {
        cx.global_mut::<Thumbs>().release();
    }
    if cx.has_global::<Switcher>() {
        let switcher = cx.global_mut::<Switcher>();
        switcher.switches.clear();
        switcher.switches.shrink_to_fit();
    }
}

/// Opens the switcher (or moves its selection when open). `grouped` opens
/// it grouped by workspace whatever "Group by workspace" says.
pub fn show(mode: Mode, forward: bool, grouped: bool, cx: &mut App) -> Result<serde_json::Value, String> {
    if let Some(off) = crate::plugins::lifecycle::off_reason(OWNER, cx) {
        return Err(off);
    }
    let cfg = config(cx).read(cx).get().switcher.clone();
    if !cfg.enabled {
        return Err(t("The window switcher is turned off (Studio → Window switcher)").to_string());
    }
    if is_open(cx) {
        let h = cx.global::<Switcher>().handle.ok_or("switcher")?;
        // Held Alt + another Tab moves the selection; a press after the
        // last one ended (released, or tapped and still in its grace)
        // starts a new switch from the updated order.
        let now = Instant::now();
        let restarted = h
            .update(cx, |v, window, cx| {
                // A pending tap only restarts when releasing commits: with
                // "Switch on release" off, Enter or a click must choose.
                let fresh = mode == Mode::Hold && v.mode == Mode::Hold && (v.closing || (release_commits(cx) && v.hold.restarts(now)));
                if fresh {
                    v.finish_now(window, cx);
                } else {
                    v.step(if forward { 1 } else { -1 }, cx);
                }
                fresh
            })
            .map_err(|e| e.to_string())?;
        if !restarted {
            return status(cx);
        }
    }
    let windows = crate::windows::init(cx);
    // Know the active window before recording a switch, so the first
    // native update after it can tell a focus change from a title change.
    let active = windows.read(cx).list().iter().find(|w| w.activated).map(|w| w.id);
    cx.default_global::<Switcher>().seed_active(active);
    let mut list = candidates(windows.read(cx).list(), &cfg, crate::hub::hub(cx).read(cx));
    if let Some(s) = cx.try_global::<Switcher>() {
        put_recent_switches_first(&mut list, &s.switches, Instant::now());
    }
    if mode == Mode::Hold {
        refresh_input_method(cx);
    }
    if list.is_empty() {
        return Ok(json!({ "open": false, "windows": 0 }));
    }
    let mut opening = if grouped || cfg.group_by_workspace {
        let focused = crate::outputs::focused_monitor(cx);
        let hub = crate::hub::hub(cx).read(cx);
        // The measured outputs (never a blocking query on the UI thread).
        let positions = cx.try_global::<crate::overlays::Outputs>().map_or(&[][..], |o| o.0.as_slice());
        let places = groups::Places { clients: &hub.clients, navigation: &hub.navigation, positions, focused_output: focused.as_deref() };
        open_with(list, forward, Some((&places, cfg.current_workspace)))
    } else {
        open_with(list, forward, None)
    };
    // Used here only: the open switcher keeps none of it.
    let recency = std::mem::take(&mut opening.recency);
    let (list, selected) = (&opening.list, opening.selected);
    if cfg.previews && cfg.style == SwitcherStyle::Carousel {
        // Drop previews of windows that are gone.
        let live: Vec<u64> = windows.read(cx).list().iter().map(|t| t.id).collect();
        cx.default_global::<Thumbs>().images.retain(|id, _| live.contains(id));
        capture_previews(list, &capture_order(list, &recency), LAST_SCALE.with(|s| s.get()), false, cx);
    }
    let (n, section_count) = (list.len(), opening.sections.len());
    let handle = cx.open_window(surface(mode, cx), move |window, cx| cx.new(|cx| SwitcherView::new(mode, opening, window, cx))).map_err(|e| format!("{e:#}"))?;
    cx.default_global::<Switcher>().handle = Some(handle);
    Ok(json!({ "open": true, "windows": n, "selected": selected, "mode": format!("{mode:?}").to_lowercase(), "grouped": section_count > 0, "sections": section_count }))
}

fn with_view(cx: &mut App, f: impl FnOnce(&mut SwitcherView, &mut Context<SwitcherView>)) -> Result<(), String> {
    if !is_open(cx) {
        return Err(t("The window switcher is not open").to_string());
    }
    let h = cx.global::<Switcher>().handle.ok_or("switcher")?;
    h.update(cx, |v, _, cx| f(v, cx)).map_err(|e| e.to_string())
}

fn status(cx: &App) -> Result<serde_json::Value, String> {
    let open = is_open(cx);
    let view = cx.try_global::<Switcher>().and_then(|s| s.handle).filter(|_| open).and_then(|h| h.read(cx).ok());
    let Some(view) = view else {
        return Ok(json!({ "open": open, "selected": 0, "windows": [], "grouped": false, "sections": [] }));
    };
    let windows: Vec<serde_json::Value> = view.list.iter().map(|t| json!({ "id": t.id, "app_id": t.app_id, "title": t.title })).collect();
    let sections: Vec<serde_json::Value> = view
        .sections
        .iter()
        .map(|s| json!({ "label": s.label.as_ref(), "output": s.output.as_ref().map(|o| o.as_ref()), "focused": s.focused, "windows": view.list[s.range()].iter().map(|t| t.id).collect::<Vec<_>>() }))
        .collect();
    Ok(json!({ "open": open, "selected": view.selected, "windows": windows, "grouped": !view.sections.is_empty(), "sections": sections }))
}

/// Alt+Tab → `switcher next`, Alt+Shift+Tab → `switcher prev`, added to
/// Mandara's compositor binds unless the chord is taken (in your config or
/// by another Mandara bind). Returns the chords added.
pub fn bind_alt_tab(cx: &mut App) -> Result<Vec<String>, String> {
    use mandara_config::compositor::{BindAction, Keybind, existing_chords};
    let target = crate::hub::hub(cx).read(cx).compositor.as_ref().map(|b| b.target()).ok_or_else(|| t("No supported compositor detected").to_string())?;
    let taken = existing_chords(target).map_err(|error| format!("{error:#}"))?;
    let wanted = [Keybind::new(&["alt"], "Tab", BindAction::Mandara("switcher next".into())), Keybind::new(&["alt", "shift"], "Tab", BindAction::Mandara("switcher prev".into()))];
    let mut added = Vec::new();
    let mut skipped = Vec::new();
    crate::state::update_config(cx, |c| {
        for bind in wanted {
            let chord = bind.chord();
            let ours = c.compositor.keybinds.iter().any(|b| b.chord() == chord);
            if ours {
                continue;
            }
            if taken.contains(&chord) {
                skipped.push(bind.display());
            } else {
                added.push(bind.display());
                c.compositor.keybinds.push(bind);
            }
        }
    });
    if !skipped.is_empty() && added.is_empty() {
        return Err(tf("Already bound in your compositor config: {chords}", &[("chords", &skipped.join(", "))]));
    }
    Ok(added)
}

/// What `switcher …` asks for.
#[derive(Copy, Clone, Debug, PartialEq, Eq)]
enum Action {
    Next,
    Prev,
    Open,
    Demo,
    Commit,
    Cancel,
    Status,
    Bind,
}

/// The actions and the one flag `switcher` takes.
const ACTIONS: [&str; 8] = ["next", "prev", "open", "commit", "cancel", "demo", "status", "bind"];
const GROUPED_FLAG: &str = "--grouped";

/// Reads `switcher <action> [--grouped]`: the action, and whether this
/// opening is grouped by workspace (only the actions that open it take the
/// flag).
fn parse_action(action: &str, flag: Option<&str>) -> Result<(Action, bool), String> {
    let action = match action {
        "next" => Action::Next,
        "prev" => Action::Prev,
        "open" => Action::Open,
        "demo" => Action::Demo,
        "commit" => Action::Commit,
        "cancel" => Action::Cancel,
        "status" => Action::Status,
        "bind" => Action::Bind,
        other => return Err(format!("unknown action {other:?}")),
    };
    match flag {
        None => Ok((action, false)),
        Some(GROUPED_FLAG) if matches!(action, Action::Next | Action::Prev | Action::Open | Action::Demo) => Ok((action, true)),
        Some(GROUPED_FLAG) => Err(t("Only next, prev, open and demo take --grouped").to_string()),
        Some(other) => Err(format!("unknown option {other:?}")),
    }
}

/// `switcher next|prev|open|commit|cancel|demo|status|bind [--grouped]`.
pub fn register(r: &mut PluginRegistry) {
    r.command(
        OWNER,
        CommandSpec::new("switcher", tk("Alt-Tab window switcher: next / prev open it or move the selection (releasing Alt switches); commit, cancel; open stays until Enter; demo previews without grabbing the keyboard; --grouped opens it grouped by workspace"), |a, cx| {
            let (action, grouped) = parse_action(a.str(0)?, a.get(1))?;
            match action {
                Action::Next => show(mode_for(crate::dismiss::origin(cx)), true, grouped, cx),
                Action::Prev => show(mode_for(crate::dismiss::origin(cx)), false, grouped, cx),
                Action::Open => show(Mode::Sticky, true, grouped, cx),
                Action::Demo => show(Mode::Demo, true, grouped, cx),
                Action::Commit => with_view(cx, |v, cx| v.commit(cx)).map(|_| json!({ "committed": true })),
                Action::Cancel => with_view(cx, |v, cx| v.cancel(cx)).map(|_| json!({ "open": false })),
                Action::Status => status(cx),
                Action::Bind => bind_alt_tab(cx).map(|added| json!({ "added": added })),
            }
        })
        .arg(ArgSpec::required("action", ArgKind::Enum, tk("what to do")).choices(&ACTIONS))
        .arg(ArgSpec::optional("view", ArgKind::Enum, tk("--grouped: one section per workspace, for next, prev, open and demo")).choices(&[GROUPED_FLAG]))
        .example("switcher next")
        .example("switcher open --grouped")
        .example("switcher demo"),
    );
}

/// A grouped section's header: a small label (the focused workspace marked
/// with a dot and the accent), a hairline, and the output when there are
/// several. In reading order, so it mirrors right to left.
fn section_header(section: &groups::Section, top: f32, width: f32, accent: mandara_theme::Color, palette: &mandara_theme::MandaraPalette) -> gpui::AnyElement {
    let muted = palette.on_surface_variant;
    div()
        .absolute()
        .left(px(0.0))
        .top(px(top))
        .w(px(width))
        .h(px(groups::HEADER_H))
        .row()
        .items_center()
        .gap(px(SECTION_HEADER_GAP))
        .when(section.focused, |el| el.child(div().flex_none().size(px(FOCUS_DOT_PX)).rounded_full().bg(accent.hsla())))
        .child(
            div()
                .min_w(px(0.0))
                .truncate()
                .text_size(px(text::label()))
                .font_weight(FontWeight::SEMIBOLD)
                .font_features(tabular_nums())
                .text_color(if section.focused { accent } else { muted }.hsla())
                .child(section.label.clone()),
        )
        .child(div().flex_1().min_w(px(HAIRLINE_MIN_W)).h(px(1.0)).bg(palette.on_surface.with_alpha(HAIRLINE_ALPHA).hsla()))
        .when_some(section.output.clone(), |el, output| el.child(div().flex_none().text_size(px(text::caption())).font_features(tabular_nums()).text_color(muted.hsla()).child(output)))
        .into_any_element()
}

impl Render for SwitcherView {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let palette = crate::glass::surface_palette(window, cx);
        let behind = crate::glass::behind_whole(&palette, window, cx);
        let f = fonts(cx);
        let cfg = config(cx).read(cx).snapshot();
        let sc = &cfg.switcher;
        let vp = window.viewport_size();
        let (sw, sh) = (f32::from(vp.width), f32::from(vp.height));

        // Counted in `diagnostics frames` while open (its own interval key).
        let _frame = crate::plugins::diagnostics::frame(cx.entity_id().as_u64());
        // Late release: the overlay got the keyboard after Alt was let go.
        if self.recheck.is_none() {
            self.judge(holding(&window.modifiers()), cx);
        }
        let now = Instant::now();

        self.open.set_target(if self.closing { 0.0 } else { 1.0 });
        let dt = self.clock.tick(now);
        let mut moving = self.open.step(dt);

        let n = self.list.len().max(1);
        let compact = sc.style == SwitcherStyle::Compact;
        let max_cols = (sc.max_columns as usize).max(1);
        let (card_w, card_h) = if compact {
            (COMPACT_TILE, COMPACT_TILE)
        } else {
            let w = sc.thumbnail_width.clamp(THUMB_W_RANGE.0, THUMB_W_RANGE.1);
            (w + CARD_PAD * 2.0, w * THUMB_ASPECT + CARD_PAD * 2.0 + if sc.captions { CAPTION_H } else { 0.0 })
        };
        // Columns that fit the screen.
        let fit = (((sw - SCREEN_MARGIN * 2.0 - PANEL_PAD * 2.0 + CARD_GAP) / (card_w + CARD_GAP)).floor() as usize).max(1);
        let header_h = if sc.show_count || compact { HEADER_H } else { 0.0 };
        let sel = self.selected.min(n - 1);
        // Grouped: as wide as the largest section, each section its header
        // and rows; content taller than the screen scrolls. Flat: one grid.
        let grid = (!self.sections.is_empty()).then(|| {
            let widest = self.sections.iter().map(|s| s.len).max().unwrap_or(1);
            let cols = widest.min(max_cols).min(fit).max(1);
            let room = (sw - SCREEN_MARGIN * 2.0 - PANEL_PAD * 2.0).max(card_w);
            let width = (cols as f32 * card_w + (cols - 1) as f32 * CARD_GAP).max(GROUPED_MIN_W.min(room));
            groups::Grid { cols, card_w, card_h, gap: CARD_GAP, width, rtl: crate::bidi::rtl() }
        });
        let cols = grid.map_or_else(|| n.min(max_cols).min(fit), |g| g.cols);
        let (content_w, content_h, visible_h, (sx, sy)) = match &grid {
            Some(g) => {
                let content_h = g.height(&self.sections);
                let room = (sh - SCREEN_MARGIN * 2.0 - PANEL_PAD * 2.0 - header_h).max(card_h + groups::HEADER_H);
                (g.width, content_h, content_h.min(room), g.slot(&self.sections, sel).unwrap_or_default())
            }
            None => {
                let rows = n.div_ceil(cols);
                let content_h = rows as f32 * card_h + (rows - 1) as f32 * CARD_GAP;
                let slot = ((sel % cols) as f32 * (card_w + CARD_GAP), (sel / cols) as f32 * (card_h + CARD_GAP));
                (cols as f32 * card_w + (cols - 1) as f32 * CARD_GAP, content_h, content_h, slot)
            }
        };
        let panel_w = content_w + PANEL_PAD * 2.0;
        let panel_h = visible_h + PANEL_PAD * 2.0 + header_h;
        let (px0, py0) = ((sw - panel_w) / 2.0, (sh - panel_h) / 2.0);
        self.hx.set_target(sx);
        self.hy.set_target(sy);
        moving |= self.hx.step(dt);
        moving |= self.hy.step(dt);
        if grid.is_some() {
            self.scroll.set_target(groups::scroll_for(sy, card_h, content_h, visible_h));
            if !self.scroll_placed {
                // Opens already scrolled to the selection.
                self.scroll.snap_to_target();
                self.scroll_placed = true;
            }
            moving |= self.scroll.step(dt);
        }
        if self.closing && (self.snap_close || self.open.value() <= 0.02) {
            window.remove_window();
        } else if moving {
            window.request_animation_frame();
        } else {
            self.clock.idle();
        }
        let p = self.open.value().clamp(0.0, 1.0);
        let scale = OPEN_SCALE_FROM + (1.0 - OPEN_SCALE_FROM) * p;
        let accent = readable(palette.primary, &palette);
        // Full-colour app icons read best at switcher sizes.
        let monochrome = false;
        LAST_SCALE.with(|s| s.set(window.scale_factor()));

        let view = &*cx;
        let card = |i: usize, cx0: f32, cy0: f32| -> gpui::AnyElement {
            let cx = view;
            let t = &self.list[i];
            let selected = i == sel;
            let body: gpui::AnyElement = if compact {
                div().size_full().flex().items_center().justify_center().child(crate::plugins::workspaces::app_icon(&t.app_id, COMPACT_ICON, palette.on_surface, monochrome, &palette)).into_any_element()
            } else {
                let tw = card_w - CARD_PAD * 2.0;
                let th = tw * THUMB_ASPECT;
                // Each card borrows its own preview: the map is never copied per frame.
                let shot = sc.previews.then(|| cx.try_global::<Thumbs>().and_then(|thumbs| thumbs.preview(t.id))).flatten();
                let preview = match shot {
                    Some(image) => img(ImageSource::Render(image)).w(px(tw)).h(px(th)).rounded(px(crate::style::radius(THUMB_RADIUS))).object_fit(ObjectFit::Contain).into_any_element(),
                    None => div()
                        .w(px(tw))
                        .h(px(th))
                        .rounded(px(crate::style::radius(THUMB_RADIUS)))
                        .bg(wash(WASH_SOFT, &palette).hsla())
                        .flex()
                        .items_center()
                        .justify_center()
                        .child(crate::plugins::workspaces::app_icon(&t.app_id, FALLBACK_ICON_PX, palette.on_surface_variant, monochrome, &palette))
                        .into_any_element(),
                };
                let app = crate::plugins::window::app_name(&t.app_id);
                let caption: SharedString = if t.title.is_empty() { app.into() } else { t.title.clone().into() };
                div()
                    .size_full()
                    .p(px(CARD_PAD))
                    .flex()
                    .flex_col()
                    .gap(px(CARD_PAD / 2.0))
                    .child(preview)
                    .when(sc.captions, |el| {
                        el.child(
                            div()
                                .h(px(CAPTION_H - CARD_PAD / 2.0))
                                .row()
                                .items_center()
                                .gap(px(6.0))
                                .child(crate::plugins::workspaces::app_icon(&t.app_id, CAPTION_ICON_PX, palette.on_surface, monochrome, &palette))
                                .child(div().flex_1().min_w(px(0.0)).text_start().truncate().text_size(px(text::body_s())).when(selected, |el| el.font_weight(FontWeight::MEDIUM)).child(crate::bidi::paragraph(caption)))
                                .when(t.minimized, |el| el.child(div().flex_none().text_size(px(text::label())).text_color(palette.on_surface_variant.hsla()).child(mandara_i18n::t("minimized")))),
                        )
                    })
                    .into_any_element()
            };
            div()
                    .id(("switcher-card", i))
                    .absolute()
                    .left(px(cx0))
                    .top(px(cy0))
                    .w(px(card_w))
                    .h(px(card_h))
                    .rounded(px(crate::style::radius(CARD_RADIUS)))
                    .cursor_pointer()
                    .opacity(if selected || !t.minimized { 1.0 } else { MINIMIZED_ALPHA })
                    .child(body)
                    .on_hover(cx.listener(move |this, hovered: &bool, _, cx| {
                        if !this.takes_input() {
                            return;
                        }
                        if *hovered {
                            this.hovered = Some(i);
                        } else if this.hovered == Some(i) {
                            this.hovered = None;
                        }
                        if *hovered && this.mode != Mode::Demo && this.pointer_moved {
                            this.selected = i;
                            cx.notify();
                        }
                    }))
                    .on_click(cx.listener(move |this, _: &ClickEvent, _, cx| {
                        if this.takes_input() {
                            this.selected = i;
                            this.commit(cx);
                        }
                    }))
                    .into_any_element()
        };
        let mut cards: Vec<gpui::AnyElement> = Vec::with_capacity(self.list.len() + self.sections.len());
        match &grid {
            Some(g) => {
                let mut top = 0.0;
                for section in &self.sections {
                    cards.push(section_header(section, top, content_w, accent, &palette));
                    for k in 0..section.len {
                        let (x, y) = g.card(top, k);
                        cards.push(card(section.start + k, x, y));
                    }
                    top = g.next_top(top, section.len);
                }
            }
            None => {
                for i in 0..self.list.len() {
                    cards.push(card(i, (i % cols) as f32 * (card_w + CARD_GAP), (i / cols) as f32 * (card_h + CARD_GAP)));
                }
            }
        }
        let ring = div()
            .absolute()
            .left(px(self.hx.value()))
            .top(px(self.hy.value()))
            .w(px(card_w))
            .h(px(card_h))
            .rounded(px(crate::style::radius(CARD_RADIUS)))
            .map(|el| {
                if crate::m3::on() {
                    return el.bg(crate::m3::Tone::secondary_container(&palette).bg.hsla());
                }
                el.bg(accent.with_alpha(RING_FILL_ALPHA).hsla())
                    .border(px(RING_PX))
                    .border_color(accent.hsla())
                    .shadow(vec![crate::plugins::panel_fx::glow(accent.with_alpha(RING_GLOW_ALPHA), RING_GLOW_BLUR, 0.0, 0.0)])
            });
        let current = self.list.get(sel);
        let header = div()
            .h(px(header_h))
            .row()
            .items_center()
            .gap(px(10.0))
            .when(sc.show_count, |el| {
                el.child(
                    div()
                        .flex_none()
                        .px(px(10.0))
                        .h(px(22.0))
                        .rounded_full()
                        .flex()
                        .items_center()
                        .bg(accent.with_alpha(0.16).hsla())
                        .text_color(accent.hsla())
                        .text_size(px(text::label()))
                        .font_weight(FontWeight::SEMIBOLD)
                        .font_features(tabular_nums())
                        .child(window_count(self.list.len())),
                )
            })
            .child(
                div()
                    .flex_1()
                    .min_w(px(0.0))
                    .text_start()
                    .truncate()
                    .text_size(px(text::body()))
                    .font_weight(FontWeight::MEDIUM)
                    .child(crate::bidi::paragraph(current.map(|t| if compact && !t.title.is_empty() { t.title.clone() } else { crate::plugins::window::app_name(&t.app_id) }).unwrap_or_default())),
            );
        let mut shadow = elevation(&palette, p);
        if behind.is_none() && !crate::m3::on() {
            shadow.extend(rim(&palette));
        }
        let panel = div()
            .absolute()
            .left(px(px0 + panel_w * (1.0 - scale) / 2.0))
            .top(px(py0 + panel_h * (1.0 - scale) / 2.0))
            .w(px(panel_w * scale))
            .h(px(panel_h * scale))
            .rounded(px(crate::style::radius(PANEL_RADIUS)))
            .bodied(behind.as_ref(), crate::style::radius(PANEL_RADIUS), crate::shell::frame_color(&palette).hsla())
            .shadow(shadow)
            .opacity(p)
            .overflow_hidden()
            // Presses on the panel never reach the outside catcher behind
            // it, and hand the gesture to the pointer.
            .id("switcher-panel")
            .occlude()
            .on_any_mouse_down(cx.listener(|this, _: &gpui::MouseDownEvent, _, _| {
                if this.takes_input() {
                    this.hold.pointer_pressed();
                }
            }))
            .on_mouse_move(cx.listener(|this, e: &gpui::MouseMoveEvent, _, cx| this.pointer_at(e.position, cx)))
            .child(
                div()
                    .p(px(PANEL_PAD))
                    .flex()
                    .flex_col()
                    .child(header)
                    .child(if grid.is_some() {
                        // The grouped sections scroll inside a clip below the
                        // header. It takes in the panel's padding, so the
                        // selection's glow fades out before its edge.
                        div()
                            .relative()
                            .flex_none()
                            .overflow_hidden()
                            .mx(px(-PANEL_PAD))
                            .mb(px(-PANEL_PAD))
                            .w(px(panel_w))
                            .h(px(visible_h + PANEL_PAD))
                            .child(div().absolute().left(px(PANEL_PAD)).top(px(-self.scroll.value())).w(px(content_w)).h(px(content_h)).child(ring).children(cards))
                    } else {
                        div().relative().w(px(panel_w - PANEL_PAD * 2.0)).h(px(panel_h - PANEL_PAD * 2.0 - header_h)).child(ring).children(cards)
                    }),
            );

        div()
            .id("switcher-root")
            .size_full()
            .relative()
            .track_focus(&self.focus)
            .font_family(f.ui.clone())
            .font_weight(crate::style::body_weight())
            .text_color(palette.on_surface.hsla())
            .on_key_down(cx.listener(|this, e: &KeyDownEvent, _, cx| this.on_key(e, cx)))
            .on_modifiers_changed(cx.listener(|this, e: &ModifiersChangedEvent, _, cx| this.on_modifiers(e, cx)))
            .on_mouse_move(cx.listener(|this, e: &gpui::MouseMoveEvent, _, cx| this.pointer_at(e.position, cx)))
            // The scrim is the outside catcher: any press on it cancels.
            .child(
                div()
                    .id("switcher-outside")
                    .absolute()
                    .inset_0()
                    .bg(gpui::black().opacity(SCRIM_ALPHA * p))
                    .on_mouse_down(MouseButton::Left, cx.listener(|this, _: &gpui::MouseDownEvent, _, cx| this.pressed_outside(cx)))
                    .on_mouse_down(MouseButton::Right, cx.listener(|this, _: &gpui::MouseDownEvent, _, cx| this.pressed_outside(cx)))
                    .on_mouse_down(MouseButton::Middle, cx.listener(|this, _: &gpui::MouseDownEvent, _, cx| this.pressed_outside(cx))),
            )
            .child(panel)
            .read_on(behind.as_ref())
    }
}

/// "3 windows", in words for a single one.
fn window_count(n: usize) -> String {
    tn("1 window", "{n} windows", n, &[("n", &n)])
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn one_window_is_counted_in_words() {
        assert_eq!(window_count(1), "1 window");
        assert_eq!(window_count(3), "3 windows");
        let arabic = |n| mandara_i18n::with_language(Some(mandara_i18n::Lang::Ar), || window_count(n));
        assert_eq!([1, 2, 3, 11].map(arabic), ["نافذة واحدة", "نافذتان", "\u{200f}3 نوافذ", "\u{200f}11 نافذة"]);
    }

    fn win(id: u64, app: &str, out: &str) -> Toplevel {
        Toplevel { id, app_id: app.into(), title: format!("{app} {id}"), outputs: vec![out.into()], activated: id == 1, ..Default::default() }
    }

    #[test]
    fn closed_window_previews_release_their_pixels_without_reopening() {
        let kept = render_image(image::RgbaImage::new(2, 2));
        let closed = render_image(image::RgbaImage::new(2, 2));
        let weak = Arc::downgrade(&closed);
        let mut thumbs = Thumbs { images: HashMap::from([(1, kept.clone()), (2, closed)]), ..Thumbs::default() };
        thumbs.retain_live(&[win(1, "terminal", "DP-1")]);
        assert!(weak.upgrade().is_none());
        assert_eq!(thumbs.images.len(), 1);
        assert!(Arc::ptr_eq(&thumbs.images[&1], &kept));
        thumbs.retain_live(&[]);
        assert!(thumbs.images.is_empty());
    }

    /// Once the switcher is closing (its plugin was switched off, or a
    /// switch was made), no key acts: Q / W can no longer close the
    /// selected window during the outro (#328).
    #[test]
    fn a_closing_switcher_takes_no_keys() {
        assert_eq!(key_act("q", false, true, false), Some(KeyAct::CloseWindow));
        assert_eq!(key_act("tab", true, true, false), Some(KeyAct::Step(-1)));
        assert_eq!(key_act("x", false, true, false), None);
        for key in ["q", "w", "tab", "right", "left", "home", "end", "enter", "space", "escape", "j", "k"] {
            for shift in [false, true] {
                for mirrored in [false, true] {
                    assert_eq!(key_act(key, shift, false, mirrored), None, "{key} acts while closing");
                }
            }
        }
    }

    /// Switching the plugin off stops the running capture batch before its
    /// next window, and a new opening replaces an older batch (#328).
    #[test]
    fn a_release_or_a_newer_batch_stops_the_running_capture() {
        let mut thumbs = Thumbs::default();
        let first = thumbs.start_batch();
        assert!(!first.load(Ordering::Acquire));
        let second = thumbs.start_batch();
        assert!(first.load(Ordering::Acquire), "a newer batch replaces the older one");
        assert!(!second.load(Ordering::Acquire));
        thumbs.release();
        assert!(second.load(Ordering::Acquire), "switched off: no further window is captured");
        assert!(thumbs.batch.is_none());
    }

    #[test]
    fn a_card_shares_its_preview_without_copying_the_map() {
        let image = render_image(image::RgbaImage::new(2, 2));
        let mut thumbs = Thumbs::default();
        assert!(thumbs.keep(thumbs.generation, 7, image.clone()));
        let capacity = thumbs.images.capacity();
        let before = Arc::strong_count(&image);
        let shown = thumbs.preview(7).expect("kept preview");
        assert!(Arc::ptr_eq(&shown, &image), "the same pixels, not a copy");
        assert_eq!(Arc::strong_count(&image), before + 1, "one handle per drawn card");
        assert!(thumbs.preview(8).is_none());
        assert_eq!(thumbs.images.capacity(), capacity, "looking up never grows the map");
    }

    #[test]
    fn captures_landing_after_a_release_are_dropped() {
        let mut thumbs = Thumbs::default();
        let started = thumbs.generation;
        assert!(thumbs.keep(started, 1, render_image(image::RgbaImage::new(2, 2))));
        // The plugin is switched off while a capture is still running.
        thumbs.release();
        assert!(thumbs.images.is_empty() && thumbs.images.capacity() == 0);
        let late = render_image(image::RgbaImage::new(2, 2));
        let weak = Arc::downgrade(&late);
        assert!(!thumbs.keep(started, 2, late), "a capture from before the release is stale");
        assert!(thumbs.images.is_empty(), "the late preview doesn't refill the released cache");
        assert!(weak.upgrade().is_none(), "and its pixels are freed");
        // A capture started after the release (the plugin is back) lands.
        assert!(thumbs.keep(thumbs.generation, 3, render_image(image::RgbaImage::new(2, 2))));
        assert_eq!(thumbs.images.len(), 1);
    }

    #[test]
    fn preview_upload_reuses_the_captured_pixel_buffer() {
        let rgba = image::RgbaImage::from_pixel(640, 400, image::Rgba([31, 82, 173, 255]));
        let pointer = rgba.as_ptr();
        let image = render_image(rgba);
        let bytes = image.as_bytes(0).unwrap();
        assert_eq!(bytes.as_ptr(), pointer, "the preview moves its capture allocation into GPUI");
        assert!(bytes.as_chunks::<4>().0.iter().all(|pixel| *pixel == [173, 82, 31, 255]));
    }

    #[test]
    fn candidates_follow_the_options() {
        let hub = crate::hub::Hub::default();
        let mut list = vec![win(1, "zed", "DP-1"), win(2, "firefox", "DP-1"), win(3, "zed", "HDMI-A-1"), win(4, mandara_core::SHELL_APP_ID, "DP-1")];
        list[1].minimized = true;
        let mut cfg = SwitcherConfig::default();
        let ids = |c: &SwitcherConfig| candidates(&list, c, &hub).iter().map(|t| t.id).collect::<Vec<_>>();
        assert_eq!(ids(&cfg), [1, 2, 3], "MRU order, shell surfaces excluded");
        cfg.include_minimized = false;
        assert_eq!(ids(&cfg), [1, 3]);
        cfg.all_outputs = false;
        assert_eq!(ids(&cfg), [1]);
        cfg = SwitcherConfig { group_by_app: true, ..SwitcherConfig::default() };
        assert_eq!(ids(&cfg), [1, 2]);
    }

    /// Right to left, the grouped view's cards run from the right: Left
    /// moves on and Right back. Tab, Up and Down keep their meaning, and
    /// the flat view (Alt+Tab as it was) never swaps.
    #[test]
    fn mirrored_cards_swap_left_and_right_only() {
        assert_eq!(key_act("left", false, true, true), Some(KeyAct::Step(1)));
        assert_eq!(key_act("right", false, true, true), Some(KeyAct::Step(-1)));
        assert_eq!(key_act("h", false, true, true), Some(KeyAct::Step(1)));
        assert_eq!(key_act("l", false, true, true), Some(KeyAct::Step(-1)));
        assert_eq!(key_act("left", false, true, false), Some(KeyAct::Step(-1)));
        for key in ["tab", "down", "j"] {
            assert_eq!(key_act(key, false, true, true), key_act(key, false, true, false), "{key}");
        }
        assert_eq!(key_act("tab", true, true, true), Some(KeyAct::Step(-1)));
    }

    /// `switcher <action> [--grouped]`: only the actions that open the
    /// switcher take the flag; the registry accepts it in the catalog's shape.
    #[test]
    fn the_switcher_command_parses_its_grouped_flag() {
        assert_eq!(parse_action("next", None), Ok((Action::Next, false)));
        assert_eq!(parse_action("open", Some("--grouped")), Ok((Action::Open, true)));
        assert_eq!(parse_action("prev", Some("--grouped")), Ok((Action::Prev, true)));
        assert_eq!(parse_action("demo", Some("--grouped")), Ok((Action::Demo, true)));
        for action in ["commit", "cancel", "status", "bind"] {
            assert!(parse_action(action, Some("--grouped")).is_err(), "{action} doesn't open the switcher");
            assert!(parse_action(action, None).is_ok());
        }
        assert!(parse_action("open", Some("--flat")).is_err());
        assert!(parse_action("grouped", None).is_err());
        for action in ACTIONS {
            assert!(parse_action(action, None).is_ok(), "{action} is listed and handled");
        }
        let mut r = PluginRegistry::default();
        register(&mut r);
        let words = |line: &str| line.split(' ').map(String::from).collect::<Vec<_>>();
        let resolved = r.commands.resolve(&words("switcher open --grouped")).expect("documented form resolves");
        assert_eq!((resolved.args.get(0), resolved.args.get(1)), (Some("open"), Some("--grouped")));
        assert!(r.commands.resolve(&words("switcher open")).is_ok(), "Alt+Tab's own commands are unchanged");
        assert!(r.commands.resolve(&words("switcher open --flat")).is_err());
        assert!(r.commands.resolve(&words("switcher open --grouped extra")).is_err());
        let spec = r.commands.all().iter().find(|c| c.path == "switcher").unwrap();
        assert!(spec.usage().contains("view"), "help shows the flag: {}", spec.usage());
        assert!(spec.examples.contains(&"switcher open --grouped"));
    }

    fn grouped_fixture() -> (Vec<Toplevel>, Vec<mandara_compositor::ClientInfo>, std::collections::HashMap<String, mandara_compositor::NavigationModel>) {
        use mandara_compositor::{ClientInfo, NavigationModel, WorkspaceStatus};
        // Most recent first: 1 (focused, workspace 2), 2 (ws 1), 3 (ws 2), 4 (ws 1), 5 (special: Other).
        let list: Vec<Toplevel> = [(1, "zed"), (2, "firefox"), (3, "foot"), (4, "mpv"), (5, "gimp")].map(|(id, app)| win(id, app, "DP-1")).into();
        let clients = [(1, 2), (2, 1), (3, 2), (4, 1)]
            .map(|(id, ws)| ClientInfo { app_id: list[id as usize - 1].app_id.clone(), title: list[id as usize - 1].title.clone(), monitor: "DP-1".into(), tags: vec![ws], focused: id == 1, ..Default::default() })
            .into();
        let workspaces = [1, 2].map(|id| WorkspaceStatus { id, name: String::new(), active: id == 2, occupied: true, urgent: false, layout: String::new() }).into();
        (list, clients, std::collections::HashMap::from([("DP-1".to_string(), NavigationModel::Workspaces { workspaces })]))
    }

    /// Alt+Tab grouped still picks the previous window first (going back,
    /// the oldest), and stepping one window at a time walks the sections
    /// in order, wrapping from Other back to the first workspace.
    #[test]
    fn keyboard_order_crosses_sections_in_order() {
        let (list, clients, navigation) = grouped_fixture();
        let places = groups::Places { clients: &clients, navigation: &navigation, positions: &[], focused_output: Some("DP-1") };
        let opening = open_with(list.clone(), true, Some((&places, false)));
        let ids = |o: &Opening| o.list.iter().map(|t| t.id).collect::<Vec<_>>();
        assert_eq!(ids(&opening), [2, 4, 1, 3, 5], "workspace 1, workspace 2, then Other");
        assert_eq!(opening.sections.iter().map(|s| s.range()).collect::<Vec<_>>(), [0..2, 2..4, 4..5]);
        assert_eq!(opening.list[opening.selected].id, 2, "the previous window, as Alt+Tab always picks");
        assert_eq!(opening.from, Some(1), "the window you were on, though grouping moved it");
        let mut at = opening.selected;
        let mut visited = Vec::new();
        for _ in 0..opening.list.len() {
            at = stepped(at, 1, opening.list.len());
            visited.push(opening.list[at].id);
        }
        assert_eq!(visited, [4, 1, 3, 5, 2], "one window at a time, across sections, then around");
        assert_eq!(opening.list[stepped(0, -1, 5)].id, 5, "back from the first window wraps to Other");
        let back = open_with(list.clone(), false, Some((&places, false)));
        assert_eq!(back.list[back.selected].id, 5, "going back: the oldest window");
        // Flat: untouched, as before.
        let flat = open_with(list, true, None);
        assert!(flat.sections.is_empty());
        assert_eq!((flat.list.iter().map(|t| t.id).collect::<Vec<_>>(), flat.selected), (vec![1, 2, 3, 4, 5], 1));
    }

    /// Previews are copied most recent first whatever the grouped order,
    /// so the window Alt+Tab picks comes first; flat, in list order as before.
    #[test]
    fn previews_are_captured_most_recent_first() {
        let (list, clients, navigation) = grouped_fixture();
        let places = groups::Places { clients: &clients, navigation: &navigation, positions: &[], focused_output: Some("DP-1") };
        let opening = open_with(list.clone(), true, Some((&places, false)));
        let captured: Vec<u64> = capture_order(&opening.list, &opening.recency).into_iter().map(|i| opening.list[i].id).collect();
        assert_eq!(captured, [1, 2, 3, 4, 5], "shown as {:?}", opening.list.iter().map(|t| t.id).collect::<Vec<_>>());
        assert_eq!(opening.list[capture_order(&opening.list, &opening.recency)[1]].id, opening.list[opening.selected].id, "the picked window right after the current one");
        let flat = open_with(list, true, None);
        assert!(flat.recency.is_empty(), "flat keeps nothing extra");
        assert_eq!(capture_order(&flat.list, &flat.recency), [0, 1, 2, 3, 4]);
    }

    /// "This workspace only" with grouping: its filter picks the windows,
    /// and they form a single section, the focused workspace.
    #[test]
    fn this_workspace_only_and_grouping_make_one_section() {
        let (all, clients, navigation) = grouped_fixture();
        let mut hub = crate::hub::Hub::default();
        hub.clients = clients;
        hub.navigation = navigation;
        let cfg = SwitcherConfig { current_workspace: true, group_by_workspace: true, ..SwitcherConfig::default() };
        let list = candidates(&all, &cfg, &hub);
        assert_eq!(list.iter().map(|t| t.id).collect::<Vec<_>>(), [1, 3, 5], "workspace 2, plus the unknown window the filter keeps");
        let places = groups::Places { clients: &hub.clients, navigation: &hub.navigation, positions: &[], focused_output: Some("DP-1") };
        let opening = open_with(list, true, Some((&places, cfg.current_workspace)));
        assert_eq!(opening.sections.len(), 1);
        assert_eq!((opening.sections[0].label.as_ref(), opening.sections[0].focused, opening.sections[0].range()), ("Workspace 2", true, 0..3));
    }

    #[test]
    fn only_keybinds_and_scripts_hold() {
        assert_eq!(mode_for(Origin::External), Mode::Hold);
        assert_eq!(mode_for(Origin::InProcess), Mode::Sticky, "launcher / hot corner: no modifier is held");
    }

    #[test]
    fn hold_release_commits() {
        let t0 = Instant::now();
        let mut g = HoldGesture::default();
        g.focus_changed(true, t0);
        let settled = t0 + crate::dismiss::DEACTIVATE_SETTLE;
        assert_eq!(g.update(true, settled), HoldVerdict::Wait);
        assert_eq!(g.update(false, settled), HoldVerdict::Commit, "letting go of Alt switches");
    }

    #[test]
    fn a_quick_tap_switches_without_waiting_for_the_focus_settle() {
        let t0 = Instant::now();
        let mut g = HoldGesture::with_grace(RELEASE_GRACE_DIRECT);
        g.focus_changed(true, t0);
        assert_eq!(g.update(true, t0), HoldVerdict::Wait);
        assert_eq!(g.update(false, t0 + Duration::from_millis(20)), HoldVerdict::Commit, "the first enter is trusted at once");
        let mut tap = HoldGesture::with_grace(RELEASE_GRACE_DIRECT);
        tap.focus_changed(true, t0);
        assert_eq!(tap.update(false, t0 + RELEASE_GRACE_DIRECT), HoldVerdict::Commit, "released before mapping: switches after the short grace");
    }

    #[test]
    fn a_second_tap_during_the_grace_starts_over() {
        let t0 = Instant::now();
        let mut g = HoldGesture::with_grace(RELEASE_GRACE);
        assert!(!g.tapped(t0), "no keyboard yet: Alt may still be down");
        g.focus_changed(true, t0);
        assert!(!g.tapped(t0 + Duration::from_millis(260)), "the held state may still be on its way through an input method");
        assert!(g.tapped(t0 + RELEASE_GRACE * 3 / 4));
        let mut held = HoldGesture::with_grace(RELEASE_GRACE);
        held.focus_changed(true, t0);
        held.update(true, t0 + Duration::from_millis(260));
        assert!(!held.restarts(t0 + RELEASE_GRACE * 3 / 4), "Alt held all along (its state came late): Tab keeps stepping");
        let mut again = g;
        assert_eq!(again.update(true, t0 + Duration::from_millis(400)), HoldVerdict::Wait);
        assert!(again.restarts(t0 + Duration::from_millis(410)), "Alt pressed again after the tap: a new switch");
        g.pointer_pressed();
        assert!(!g.tapped(t0 + RELEASE_GRACE), "a click decides instead");
    }

    #[test]
    fn input_methods_keep_the_long_grace() {
        let env = |k: &str, v: &str| vec![(k.to_string(), v.to_string())];
        assert!(names_input_method(env("XMODIFIERS", "@im=fcitx"), []));
        assert!(names_input_method(env("GTK_IM_MODULE", "ibus"), []));
        assert!(!names_input_method(env("GTK_IM_MODULE", "simple"), []));
        assert!(!names_input_method(env("XMODIFIERS", "@im=none"), []));
        assert!(!names_input_method(env("PATH", "/usr/bin"), ["foot\n".to_string()]));
        assert!(names_input_method([], ["fcitx5\n".to_string()]), "a running daemon counts without any variable");
    }

    #[test]
    fn hover_needs_real_travel() {
        let at = |x: f32, y: f32| gpui::point(px(x), px(y));
        assert!(!travelled(at(100.0, 100.0), at(101.0, 100.0)), "a 1 px nudge keeps the keyboard's choice");
        assert!(!travelled(at(100.0, 100.0), at(108.0, 108.0)));
        assert!(travelled(at(100.0, 100.0), at(112.0, 100.0)));
    }

    #[test]
    fn the_window_just_switched_to_counts_as_most_recent() {
        let t0 = Instant::now();
        let ids = |l: &[Toplevel]| l.iter().map(|t| t.id).collect::<Vec<_>>();
        let mut list = vec![win(1, "a", "DP-1"), win(2, "b", "DP-1"), win(3, "c", "DP-1")];
        put_recent_switches_first(&mut list, &[(1, 2, t0)], t0 + Duration::from_millis(80));
        assert_eq!(ids(&list), [2, 1, 3], "A → B not reported yet: the next tap goes back to A");
        let mut list = vec![win(2, "b", "DP-1"), win(1, "a", "DP-1"), win(3, "c", "DP-1")];
        put_recent_switches_first(&mut list, &[(1, 2, t0)], t0);
        assert_eq!(ids(&list), [2, 1, 3], "already reported: unchanged");
        let mut list = vec![win(3, "c", "DP-1"), win(1, "a", "DP-1"), win(2, "b", "DP-1")];
        put_recent_switches_first(&mut list, &[(1, 2, t0)], t0);
        assert_eq!(ids(&list), [3, 1, 2], "focus moved elsewhere since: trust the compositor");
        let mut list = vec![win(1, "a", "DP-1"), win(2, "b", "DP-1")];
        put_recent_switches_first(&mut list, &[(1, 2, t0)], t0 + RECENT_SWITCH + Duration::from_millis(1));
        assert_eq!(ids(&list), [1, 2], "too long ago");
        let switches = [(1, 3, t0), (3, 1, t0)];
        let mut list = vec![win(1, "a", "DP-1"), win(2, "b", "DP-1"), win(3, "c", "DP-1")];
        put_recent_switches_first(&mut list, &switches, t0);
        assert_eq!(ids(&list), [1, 3, 2], "A → C → A, neither reported: the next tap goes back to C");
        let mut list = vec![win(3, "c", "DP-1"), win(1, "a", "DP-1"), win(2, "b", "DP-1")];
        put_recent_switches_first(&mut list, &switches, t0);
        assert_eq!(ids(&list), [1, 3, 2], "only A → C reported");
        // A → C long enough ago to expire alone, C → A still recent.
        let switches = [(1, 3, t0), (3, 1, t0 + Duration::from_millis(500))];
        let mut list = vec![win(1, "a", "DP-1"), win(2, "b", "DP-1"), win(3, "c", "DP-1")];
        put_recent_switches_first(&mut list, &switches, t0 + Duration::from_millis(1600));
        assert_eq!(ids(&list), [1, 3, 2], "A → C expires with the C → A it led to");
        let mut list = vec![win(1, "a", "DP-1"), win(2, "b", "DP-1"), win(3, "c", "DP-1")];
        put_recent_switches_first(&mut list, &switches, t0 + Duration::from_millis(2100));
        assert_eq!(ids(&list), [1, 2, 3], "the whole chain expired");
        // An expired switch the recent one doesn't start from stays expired.
        let switches = [(2, 3, t0), (1, 2, t0 + Duration::from_millis(500))];
        let mut list = vec![win(1, "a", "DP-1"), win(2, "b", "DP-1"), win(3, "c", "DP-1")];
        put_recent_switches_first(&mut list, &switches, t0 + Duration::from_millis(1600));
        assert_eq!(ids(&list), [2, 1, 3]);
    }

    #[test]
    fn a_fresh_switcher_keeps_its_first_switches_through_a_title_update() {
        let t0 = Instant::now();
        let mut sw = Switcher::default();
        // Opening learns that A is active before anything is recorded.
        sw.seed_active(Some(1));
        sw.record_switch(1, 3, t0);
        sw.record_switch(3, 1, t0);
        // A title update that still reports A says nothing about A → C → A.
        sw.native_update(Some(1));
        assert_eq!(sw.switches, [(1, 3, t0), (3, 1, t0)]);
        // Without the seed, that same update would have been read as a focus change.
        let mut unseeded = Switcher::default();
        unseeded.record_switch(1, 3, t0);
        unseeded.record_switch(3, 1, t0);
        unseeded.native_update(Some(1));
        assert!(unseeded.switches.is_empty());
    }

    #[test]
    fn only_a_focus_change_acknowledges_switches() {
        let t0 = Instant::now();
        let mut switches = vec![(1, 3, t0), (3, 1, t0)];
        let mut seen = Some(1);
        acknowledge_switches(&mut switches, &mut seen, Some(1));
        assert_eq!(switches.len(), 2, "a title update still reporting A acknowledges nothing");
        acknowledge_switches(&mut switches, &mut seen, Some(3));
        assert_eq!(switches, [(3, 1, t0)], "C reported: A → C is done");
        acknowledge_switches(&mut switches, &mut seen, Some(1));
        assert!(switches.is_empty());
        let mut switches = vec![(1, 2, t0), (2, 1, t0), (1, 2, t0)];
        let mut seen = Some(1);
        acknowledge_switches(&mut switches, &mut seen, Some(2));
        assert_eq!(switches, [(2, 1, t0), (1, 2, t0)], "a repeated target acknowledges only its first switch");
        let mut list = vec![win(2, "b", "DP-1"), win(1, "a", "DP-1")];
        put_recent_switches_first(&mut list, &switches, t0);
        assert_eq!(list.iter().map(|t| t.id).collect::<Vec<_>>(), [2, 1], "the rest replay to the same order");
    }

    #[test]
    fn late_release_commits_after_grace() {
        let t0 = Instant::now();
        let mut g = HoldGesture::default();
        assert_eq!(g.update(false, t0), HoldVerdict::Wait, "no keyboard yet: nothing known");
        g.focus_changed(true, t0);
        assert!(matches!(g.update(false, t0), HoldVerdict::Recheck(_)));
        assert_eq!(g.update(false, t0 + RELEASE_GRACE.max(crate::dismiss::DEACTIVATE_SETTLE)), HoldVerdict::Commit);
    }

    #[test]
    fn click_leave_enter_is_not_a_release() {
        // Alt held, then a click: MangoWM sends leave+enter before the
        // press, and the re-entry may carry "nothing held".
        let t0 = Instant::now();
        let mut g = HoldGesture::default();
        g.focus_changed(true, t0);
        let later = t0 + Duration::from_secs(1);
        assert_eq!(g.update(true, later), HoldVerdict::Wait);
        g.focus_changed(false, later);
        g.focus_changed(true, later);
        assert!(matches!(g.update(false, later), HoldVerdict::Recheck(_)), "deferred, not committed");
        g.pointer_pressed();
        let settled = later + crate::dismiss::DEACTIVATE_SETTLE;
        assert_eq!(g.update(false, settled), HoldVerdict::Wait, "the click decides");
    }

    #[test]
    fn release_after_focus_settles_still_commits() {
        let t0 = Instant::now();
        let mut g = HoldGesture::default();
        g.focus_changed(true, t0);
        assert_eq!(g.update(true, t0), HoldVerdict::Wait);
        // The focus blip was an artifact; Alt really is up afterwards.
        g.focus_changed(true, t0 + Duration::from_millis(500));
        let settled = t0 + Duration::from_millis(500) + crate::dismiss::DEACTIVATE_SETTLE;
        assert_eq!(g.update(false, settled), HoldVerdict::Commit);
    }

    #[test]
    fn selection_starts_on_the_previous_window() {
        assert_eq!(initial_selection(0, true), 0);
        assert_eq!(initial_selection(1, true), 0);
        assert_eq!(initial_selection(5, true), 1);
        assert_eq!(initial_selection(5, false), 4);
    }
}
