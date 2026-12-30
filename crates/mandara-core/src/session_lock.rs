//! `ext-session-lock-v1` lock surfaces rendered into `wl_shm` buffers.
//!
//! GPUI cannot host a session-lock surface: every GPUI window receives its
//! role (`xdg_toplevel` / `zwlr_layer_surface_v1`) the moment it is created,
//! while `ext_session_lock_v1.get_lock_surface` requires a role-less
//! `wl_surface`, and GPUI has no off-screen renderer on Wayland to borrow
//! pixels from. The lock therefore owns its own Wayland connection and asks a
//! [`LockApp`] to paint each surface with `tiny-skia` (premultiplied RGBA),
//! which is then copied into shared-memory buffers.
//!
//! Two modes share every line of rendering and input code:
//!
//! * [`LockMode::Session`] — locks the session with `ext_session_lock_v1`,
//!   one lock surface per output (outputs hot-plugged while locked get one
//!   too). The process only ever leaves through `unlock_and_destroy` after
//!   the app reports a successful authentication, or when the compositor
//!   refuses / ends the lock (`finished`).
//! * [`LockMode::Demo`] — a preview: plain `zwlr_layer_shell_v1` overlay
//!   surfaces with exclusive keyboard focus; nothing is locked.
//!
//! Fractional scaling uses `wp_fractional_scale_v1` + `wp_viewporter` when
//! available (crisp at 1.25× / 1.5×), else the integer buffer scale.

use std::fs::File;
use std::os::fd::{AsFd as _, BorrowedFd};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::{Duration, Instant};

use anyhow::{Context as _, Result, bail};
use wayland_client::globals::{GlobalListContents, registry_queue_init};
use wayland_client::protocol::{
    wl_buffer, wl_callback, wl_compositor, wl_keyboard, wl_output, wl_pointer, wl_registry, wl_seat, wl_shm, wl_shm_pool,
    wl_surface,
};
use wayland_client::{Connection, Dispatch, Proxy, QueueHandle, WEnum};
use wayland_protocols::ext::session_lock::v1::client::{ext_session_lock_manager_v1, ext_session_lock_surface_v1, ext_session_lock_v1};
use wayland_protocols::wp::fractional_scale::v1::client::{wp_fractional_scale_manager_v1, wp_fractional_scale_v1};
use wayland_protocols::wp::viewporter::client::{wp_viewport, wp_viewporter};
use wayland_protocols_wlr::layer_shell::v1::client::{zwlr_layer_shell_v1, zwlr_layer_surface_v1};
use wayland_protocols_wlr::output_power_management::v1::client::{zwlr_output_power_manager_v1, zwlr_output_power_v1};
use xkbcommon::xkb;

// ───────────────────────────── public API ─────────────────────────────

/// How the lock screen is presented.
#[derive(Copy, Clone, Debug, PartialEq, Eq)]
pub enum LockMode {
    /// Really lock the session (`ext-session-lock-v1`).
    Session,
    /// Preview on overlay layer surfaces; nothing is locked.
    Demo,
}

/// What the app wants after an update.
#[derive(Copy, Clone, Debug, PartialEq, Eq)]
pub enum AppControl {
    Continue,
    /// Authentication succeeded and the exit animation finished.
    Unlock,
    /// Leave without unlocking (honoured only in demo mode).
    Exit,
}

/// One key press (or auto-repeat) after xkb translation.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct KeyInput {
    /// Raw xkb keysym (`xkb::keysyms::KEY_*`).
    pub keysym: u32,
    /// Text the key produces (empty for control keys).
    pub utf8: String,
    pub ctrl: bool,
    pub alt: bool,
}

/// Keyboard state worth showing (Caps Lock warning, layout name).
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct KeyboardState {
    pub caps_lock: bool,
    pub layout: String,
}

/// The surface being painted.
#[derive(Clone, Debug)]
pub struct SurfaceInfo {
    /// Output name (`DP-1`), when the compositor reports it.
    pub output: String,
    /// Logical size.
    pub width: u32,
    pub height: u32,
    /// Physical pixels per logical pixel.
    pub scale: f32,
    /// The output that currently holds keyboard focus (or the first one).
    pub focused: bool,
}

/// Aggregate display-power transitions observed while locked.
#[derive(Copy, Clone, Debug, PartialEq, Eq)]
pub enum DisplayPower {
    /// Every reporting display entered power-off (or all outputs disconnected).
    Off,
    /// At least one display powered back on (or reconnected) after displays
    /// were off.
    On,
}

/// Axis-aligned physical-pixel rectangle describing a damaged or repairable
/// region of a `wl_shm` lock surface buffer.
#[derive(Copy, Clone, Debug, Default, PartialEq, Eq)]
pub struct DamageRect {
    pub x: u32,
    pub y: u32,
    pub width: u32,
    pub height: u32,
}

impl DamageRect {
    /// Empty damage rectangle covering zero pixels.
    pub const EMPTY: Self = Self { x: 0, y: 0, width: 0, height: 0 };

    /// Rectangle covering an entire `width × height` buffer.
    pub const fn full(width: u32, height: u32) -> Self {
        Self { x: 0, y: 0, width, height }
    }

    /// Whether this rectangle covers zero pixels.
    pub const fn is_empty(self) -> bool {
        self.width == 0 || self.height == 0
    }

    /// Clamps this rectangle to `0..width` × `0..height`.
    pub fn clamp(self, width: u32, height: u32) -> Self {
        if self.is_empty() || self.x >= width || self.y >= height {
            return Self::EMPTY;
        }
        let x1 = self.x.saturating_add(self.width).min(width);
        let y1 = self.y.saturating_add(self.height).min(height);
        Self { x: self.x, y: self.y, width: x1.saturating_sub(self.x), height: y1.saturating_sub(self.y) }
    }

    /// Tightest bounding rectangle containing both `self` and `other`.
    pub fn union(self, other: Self) -> Self {
        if self.is_empty() {
            return other;
        }
        if other.is_empty() {
            return self;
        }
        let x0 = self.x.min(other.x);
        let y0 = self.y.min(other.y);
        let x1 = self.x.saturating_add(self.width).max(other.x.saturating_add(other.width));
        let y1 = self.y.saturating_add(self.height).max(other.y.saturating_add(other.height));
        Self { x: x0, y: y0, width: x1.saturating_sub(x0), height: y1.saturating_sub(y0) }
    }

    /// Whether `self` and `other` share at least one pixel.
    pub fn intersects(self, other: Self) -> bool {
        if self.is_empty() || other.is_empty() {
            return false;
        }
        let ax1 = self.x.saturating_add(self.width);
        let ay1 = self.y.saturating_add(self.height);
        let bx1 = other.x.saturating_add(other.width);
        let by1 = other.y.saturating_add(other.height);
        self.x < bx1 && other.x < ax1 && self.y < by1 && other.y < ay1
    }

    /// Whether every pixel of `other` lies inside `self`.
    pub fn contains(self, other: Self) -> bool {
        if other.is_empty() {
            return true;
        }
        if self.is_empty() {
            return false;
        }
        let ax1 = self.x.saturating_add(self.width);
        let ay1 = self.y.saturating_add(self.height);
        let bx1 = other.x.saturating_add(other.width);
        let by1 = other.y.saturating_add(other.height);
        self.x <= other.x && self.y <= other.y && bx1 <= ax1 && by1 <= ay1
    }

    /// Builds a clamped physical-pixel rectangle from floating-point corners
    /// `(x0, y0)..(x1, y1)`, expanding outward to integer pixel boundaries.
    pub fn from_f32_bounds(x0: f32, y0: f32, x1: f32, y1: f32, max_w: u32, max_h: u32) -> Self {
        if max_w == 0 || max_h == 0 || !x0.is_finite() || !y0.is_finite() || !x1.is_finite() || !y1.is_finite() {
            return Self::EMPTY;
        }
        let left = (x0.floor().max(0.0) as u32).min(max_w);
        let top = (y0.floor().max(0.0) as u32).min(max_h);
        let right = (x1.ceil().max(0.0) as u32).min(max_w);
        let bottom = (y1.ceil().max(0.0) as u32).min(max_h);
        if right <= left || bottom <= top {
            Self::EMPTY
        } else {
            Self { x: left, y: top, width: right - left, height: bottom - top }
        }
    }

    /// Converts a non-empty rectangle to `(x, y, width, height)` for
    /// `wl_surface.damage_buffer`.
    pub fn to_wayland(self) -> Option<(i32, i32, i32, i32)> {
        if self.is_empty() {
            return None;
        }
        Some((
            i32::try_from(self.x).ok()?,
            i32::try_from(self.y).ok()?,
            i32::try_from(self.width).ok()?,
            i32::try_from(self.height).ok()?,
        ))
    }
}

/// The lock screen's brain: input, animation and painting.
pub trait LockApp {
    /// The compositor confirmed the lock (immediately in demo mode).
    fn locked(&mut self) {}
    fn key(&mut self, key: KeyInput);
    /// The pointer moved or a button was pressed (lock grace periods).
    fn pointer_activity(&mut self) {}
    /// Display power transitioned while the lock screen is active.
    fn display_power(&mut self, _power: DisplayPower) {}
    fn keyboard(&mut self, _state: &KeyboardState) {}
    /// Optional non-blocking file descriptor whose readability wakes the
    /// event loop early (e.g. an eventfd signalled by a background watcher).
    fn wake_fd(&self) -> Option<BorrowedFd<'_>> {
        None
    }
    /// Advances animations and polls authentication.
    fn update(&mut self, now: Instant) -> AppControl;
    /// Whether the surfaces must be repainted.
    fn needs_redraw(&self) -> bool;
    /// Whether `surface` specifically needs a repaint on this tick.
    ///
    /// Defaults to [`LockApp::needs_redraw`]. Implementations whose animation
    /// is confined to the focused output can return `false` for idle unfocused
    /// outputs while compositor-driven repaints (resize, focus change, lock
    /// confirmation) still trigger a full paint.
    fn surface_needs_redraw(&self, _surface: &SurfaceInfo) -> bool {
        self.needs_redraw()
    }
    /// Paints one surface (premultiplied RGBA, physical pixels).
    fn draw(&mut self, surface: &SurfaceInfo, pixmap: &mut tiny_skia::PixmapMut<'_>, now: Instant);
    /// Paints `surface` into `pixmap` and returns the region that changed
    /// since the previous committed frame (`current_damage`).
    ///
    /// `repair` is the region that `pixmap` (a reused double/triple-buffered
    /// `wl_shm` buffer) is missing relative to the previously committed frame,
    /// or `None` when `pixmap` already holds the previous frame verbatim.
    ///
    /// Implementations that paint partially MUST overwrite every pixel inside
    /// `union(current_damage, repair)` in premultiplied RGBA without reading
    /// back pre-existing pixels from `pixmap` (which may hold BGRA pixels when
    /// the compositor lacks `ABGR8888`), and MUST NOT modify pixels outside
    /// `union(current_damage, repair)`.
    ///
    /// Defaults to calling [`LockApp::draw`] and returning the full buffer.
    fn draw_region(
        &mut self,
        surface: &SurfaceInfo,
        pixmap: &mut tiny_skia::PixmapMut<'_>,
        now: Instant,
        _repair: Option<DamageRect>,
    ) -> DamageRect {
        self.draw(surface, pixmap, now);
        DamageRect::full(pixmap.width(), pixmap.height())
    }
    /// Every surface that needed it was painted this round.
    fn drawn(&mut self) {}
    /// Longest sleep before the next [`LockApp::update`] (input wakes earlier).
    fn next_wakeup(&self, now: Instant) -> Duration;
}

/// Why [`run`] returned.
#[derive(Copy, Clone, Debug, PartialEq, Eq)]
pub enum LockOutcome {
    /// Authenticated and unlocked (or the demo was dismissed).
    Unlocked,
    /// The compositor ended the lock on its own after confirming it.
    EndedByCompositor,
}

/// Why [`run`] failed, and whether the session may still be locked.
#[derive(Debug)]
pub struct LockError {
    pub error: anyhow::Error,
    /// The lock request had been sent and was not resolved (neither unlocked
    /// nor refused or ended by the compositor) when this happened, so the
    /// session is locked or about to be, with no one left to unlock it. That
    /// covers a lock the compositor has not confirmed yet: it may confirm it
    /// after this process is gone, so the caller must put a new locker up
    /// rather than assume nothing was locked. Always `false` for the demo.
    pub locked: bool,
}

impl std::fmt::Display for LockError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "{:#}", self.error)
    }
}

impl std::error::Error for LockError {}

// ───────────────────────── protocol state machine ─────────────────────────

/// Lifecycle of an `ext_session_lock_v1` object.
///
/// The protocol has sharp edges this encodes: `unlock_and_destroy` is a
/// protocol error before `locked`, plain `destroy` is one after `locked`
/// (unless `finished` came), and the app must never be able to leave a
/// confirmed lock without authenticating.
#[derive(Copy, Clone, Debug, PartialEq, Eq)]
pub enum LockPhase {
    /// `lock` sent, waiting for `locked` or `finished`.
    Pending,
    /// Authentication succeeded before the compositor confirmed the lock.
    PendingUnlock,
    /// The session is locked.
    Locked,
    /// `unlock_and_destroy` sent.
    Unlocked,
    /// The compositor refused the lock (`finished` before `locked`).
    Denied,
    /// The compositor ended a confirmed lock (`finished` after `locked`).
    Ended,
}

#[derive(Copy, Clone, Debug, PartialEq, Eq)]
pub enum LockEvent {
    Locked,
    Finished,
    AuthSucceeded,
    /// The app asked to leave without authenticating.
    ExitRequested,
}

/// What the client must send in response to a [`LockEvent`].
#[derive(Copy, Clone, Debug, PartialEq, Eq)]
pub enum LockAction {
    None,
    UnlockAndDestroy,
    Destroy,
}

impl LockPhase {
    pub fn on(self, event: LockEvent) -> (LockPhase, LockAction) {
        use LockAction as A;
        use LockEvent as E;
        use LockPhase as P;
        match (self, event) {
            (P::Pending, E::Locked) => (P::Locked, A::None),
            (P::Pending | P::PendingUnlock, E::Finished) => (P::Denied, A::Destroy),
            (P::Pending, E::AuthSucceeded) => (P::PendingUnlock, A::None),
            (P::PendingUnlock, E::Locked) => (P::Unlocked, A::UnlockAndDestroy),
            (P::Locked, E::AuthSucceeded) => (P::Unlocked, A::UnlockAndDestroy),
            (P::Locked, E::Finished) => (P::Ended, A::Destroy),
            // Never leave a lock (pending or confirmed) without authenticating.
            (P::Pending | P::PendingUnlock | P::Locked, E::ExitRequested) => (self, A::None),
            (phase, _) => (phase, A::None),
        }
    }

    /// The event loop is over.
    pub fn is_terminal(self) -> bool {
        matches!(self, LockPhase::Unlocked | LockPhase::Denied | LockPhase::Ended)
    }
}

// ───────────────────────────── wayland state ─────────────────────────────

enum Role {
    Lock(ext_session_lock_surface_v1::ExtSessionLockSurfaceV1),
    Layer(zwlr_layer_surface_v1::ZwlrLayerSurfaceV1),
}

struct ShmBuffer {
    buffer: wl_buffer::WlBuffer,
    busy: Arc<AtomicBool>,
    map: memmap2::MmapMut,
    _file: File,
    width: u32,
    height: u32,
    /// Region that this buffer is missing relative to the surface's last
    /// committed frame (`Some(full)` when freshly allocated).
    pending_repair: Option<DamageRect>,
}

impl Drop for ShmBuffer {
    fn drop(&mut self) {
        self.buffer.destroy();
    }
}

struct LockSurface {
    surface: wl_surface::WlSurface,
    role: Role,
    viewport: Option<wp_viewport::WpViewport>,
    fractional: Option<wp_fractional_scale_v1::WpFractionalScaleV1>,
    width: u32,
    height: u32,
    configured: bool,
    /// Preferred fractional scale ×120 (`wp_fractional_scale_v1`).
    scale120: u32,
    /// Integer buffer scale (fallback path).
    buffer_scale: i32,
    frame_pending: bool,
    dirty: bool,
    /// Latches an app-requested redraw observed while this surface was blocked
    /// (`frame_pending` or no free buffer) so a sibling output calling
    /// `app.drawn()` cannot silently drop this output's repaint.
    pending_app_redraw: bool,
    /// Last focus value painted for this surface so focus switches force a
    /// full repaint on both the losing and gaining outputs.
    last_focused: Option<bool>,
    buffers: Vec<ShmBuffer>,
}

impl LockSurface {
    fn physical_size(&self) -> (u32, u32, f32) {
        physical_size_of(self.width, self.height, self.viewport.is_some(), self.scale120, self.buffer_scale)
    }

    fn uses_fractional_scale(&self) -> bool {
        uses_fractional_scale(self.viewport.is_some(), self.scale120)
    }

    fn attach_buffer_scale(&self) -> i32 {
        attach_buffer_scale(self.viewport.is_some(), self.scale120, self.buffer_scale)
    }

    fn destroy(self) {
        if let Some(f) = &self.fractional {
            f.destroy();
        }
        if let Some(v) = &self.viewport {
            v.destroy();
        }
        match &self.role {
            Role::Lock(l) => l.destroy(),
            Role::Layer(l) => l.destroy(),
        }
        drop(self.buffers);
        self.surface.destroy();
    }
}

struct Output {
    global: u32,
    output: wl_output::WlOutput,
    name: String,
    scale: i32,
    surface: Option<LockSurface>,
    power: Option<zwlr_output_power_v1::ZwlrOutputPowerV1>,
    watch: PowerWatch,
}

/// The wait before a display-power watcher that failed is asked for again,
/// doubled with every failure in a row up to the longest.
const POWER_RETRY: Duration = Duration::from_secs(5);
const POWER_RETRY_MAX: Duration = Duration::from_secs(300);

/// What is known about one output's power.
#[derive(Default)]
struct PowerWatch {
    /// Last power state reported by `zwlr_output_power_v1` (`None` if the
    /// compositor lacks the protocol or has not reported a mode yet). A
    /// watcher that fails leaves it: the display is still what it was.
    on: Option<bool>,
    /// Failures since a mode was last reported.
    failures: u32,
    /// When a failed watcher is asked for again.
    retry: Option<Instant>,
}

impl PowerWatch {
    fn mode(&mut self, on: bool) {
        *self = Self { on: Some(on), ..Self::default() };
    }

    /// The compositor dropped the watcher: the output is going away, or
    /// another program controls its power for now.
    fn failed(&mut self, now: Instant) {
        let wait = POWER_RETRY.saturating_mul(1 << self.failures.min(u32::BITS - 1)).min(POWER_RETRY_MAX);
        self.failures += 1;
        self.retry = Some(now + wait);
    }

    /// Whether to ask again now (answered once per failure).
    fn due(&mut self, now: Instant) -> bool {
        self.retry.take_if(|at| *at <= now).is_some()
    }
}

/// Computes whether the aggregate display set is currently off from each
/// output's reported power mode.
///
/// * Zero connected outputs (e.g. a DisplayPort monitor that hot-unplugs on
///   DPMS off) counts as displays off.
/// * When at least one output reports a power mode, displays are off only
///   when every reporting output is `false` (so a closed laptop lid beside an
///   active external display stays `false`).
/// * When no output reports power modes, connected outputs are treated as on.
fn aggregate_displays_off(power_states: impl IntoIterator<Item = Option<bool>>) -> bool {
    let mut count = 0usize;
    let mut reported = 0usize;
    let mut any_on = false;
    for state in power_states {
        count += 1;
        if let Some(on) = state {
            reported += 1;
            any_on |= on;
        }
    }
    count == 0 || (reported > 0 && !any_on)
}

/// Computes the aggregate display-off state after an output is removed.
/// Removing an output can turn the aggregate state off (when zero outputs
/// remain), never on: dropping a sleeping output while another output has an
/// unknown power mode (`None`) must not fire a spurious `DisplayPower::On`.
fn next_displays_off_after_removal(was_off: bool, remaining: impl IntoIterator<Item = Option<bool>>) -> bool {
    was_off || aggregate_displays_off(remaining)
}

/// What the app hears about the displays right after the lock is confirmed:
/// only that they are off already.
fn power_at_lock(displays_off: bool) -> Vec<DisplayPower> {
    if displays_off { vec![DisplayPower::Off] } else { Vec::new() }
}

#[derive(Default)]
struct Keyboard {
    context: Option<xkb::Context>,
    keymap: Option<xkb::Keymap>,
    state: Option<xkb::State>,
    /// Keys per second and delay before repeating (`wl_keyboard.repeat_info`).
    rate: i32,
    delay: i32,
    /// Held key (evdev code) and when it fires next.
    repeat: Option<(u32, Instant)>,
    shown: KeyboardState,
}

/// A bound `wl_seat` and the devices taken from it.
struct Seat {
    /// The registry name, to release the seat when its global goes away.
    global: u32,
    seat: wl_seat::WlSeat,
    keyboard: Option<wl_keyboard::WlKeyboard>,
    pointer: Option<wl_pointer::WlPointer>,
}

impl Seat {
    fn new(global: u32, seat: wl_seat::WlSeat) -> Self {
        Self { global, seat, keyboard: None, pointer: None }
    }

    /// Releases the keyboard if there is one; whether there was one. (A
    /// `release` request exists from the version that added it on.)
    fn release_keyboard(&mut self) -> bool {
        let Some(keyboard) = self.keyboard.take() else { return false };
        if keyboard.version() >= KEYBOARD_RELEASE_SINCE {
            keyboard.release();
        }
        true
    }

    fn release_pointer(&mut self) {
        if let Some(pointer) = self.pointer.take()
            && pointer.version() >= POINTER_RELEASE_SINCE
        {
            pointer.release();
        }
    }

    /// Releases the devices and the seat itself; whether a keyboard went.
    fn release(mut self) -> bool {
        let had_keyboard = self.release_keyboard();
        self.release_pointer();
        if self.seat.version() >= SEAT_RELEASE_SINCE {
            self.seat.release();
        }
        had_keyboard
    }
}

/// Interface versions that added `release` to `wl_keyboard`, `wl_pointer`
/// and `wl_seat`.
const KEYBOARD_RELEASE_SINCE: u32 = 3;
const POINTER_RELEASE_SINCE: u32 = 3;
const SEAT_RELEASE_SINCE: u32 = 5;

struct State {
    mode: LockMode,
    qh: QueueHandle<State>,
    compositor: wl_compositor::WlCompositor,
    shm: wl_shm::WlShm,
    abgr: bool,
    layer_shell: Option<zwlr_layer_shell_v1::ZwlrLayerShellV1>,
    lock: Option<ext_session_lock_v1::ExtSessionLockV1>,
    viewporter: Option<wp_viewporter::WpViewporter>,
    fractional: Option<wp_fractional_scale_manager_v1::WpFractionalScaleManagerV1>,
    output_power: Option<zwlr_output_power_manager_v1::ZwlrOutputPowerManagerV1>,
    outputs: Vec<Output>,
    seats: Vec<Seat>,
    kb: Keyboard,
    /// Output (global name) whose surface has keyboard focus.
    focus: Option<u32>,
    phase: LockPhase,
    /// Aggregate display power state (`true` when every reporting output is
    /// off or all outputs are disconnected).
    displays_off: bool,
    /// Display-power transitions observed after the lock was confirmed.
    pending_display_power: Vec<DisplayPower>,
    /// Lock events not yet handed to the app.
    pending_keys: Vec<KeyInput>,
    keyboard_changed: bool,
    locked_notice: bool,
    closed: bool,
    /// Pointer input since the last loop iteration.
    pointer_activity: bool,
}

impl State {
    fn output_mut(&mut self, global: u32) -> Option<&mut Output> {
        self.outputs.iter_mut().find(|o| o.global == global)
    }

    fn surface_mut(&mut self, global: u32) -> Option<&mut LockSurface> {
        self.output_mut(global).and_then(|o| o.surface.as_mut())
    }

    /// Binds a `zwlr_output_power_v1` watcher for `outputs[index]` when the
    /// compositor advertises `wlr-output-power-management-unstable-v1`.
    fn attach_output_power(&mut self, index: usize) {
        if self.outputs[index].power.is_some() {
            return;
        }
        if let Some(manager) = &self.output_power {
            let out = &mut self.outputs[index];
            out.power = Some(manager.get_output_power(&out.output, &self.qh, out.global));
        }
    }

    /// Asks again for the watchers whose wait is over.
    fn retry_output_power(&mut self, now: Instant) {
        for i in 0..self.outputs.len() {
            if self.outputs[i].watch.due(now) {
                self.attach_output_power(i);
            }
        }
    }

    /// Recomputes aggregate display power and queues a [`DisplayPower`] event
    /// on transitions that occur while the lock is active (initial modes sent
    /// during connect update `displays_off` silently without queueing).
    fn sync_display_power(&mut self) {
        let now_off = aggregate_displays_off(self.outputs.iter().map(|o| o.watch.on));
        self.apply_displays_off(now_off);
    }

    /// Recomputes aggregate display power after an output disappears. Output
    /// removal can turn the aggregate state off (when the last output
    /// disappears), never on: removing a powered-off monitor while another
    /// monitor's power mode is unknown (`None`) must not fire a spurious wake.
    fn sync_display_power_after_removal(&mut self) {
        let now_off = next_displays_off_after_removal(self.displays_off, self.outputs.iter().map(|o| o.watch.on));
        self.apply_displays_off(now_off);
    }

    fn apply_displays_off(&mut self, now_off: bool) {
        if now_off == self.displays_off {
            return;
        }
        self.displays_off = now_off;
        if self.phase == LockPhase::Locked {
            self.pending_display_power.push(if now_off { DisplayPower::Off } else { DisplayPower::On });
        }
    }

    /// Creates the lock (or demo) surface for an output that lacks one.
    fn ensure_surface(&mut self, index: usize) {
        if self.phase.is_terminal() || self.outputs[index].surface.is_some() {
            return;
        }
        let qh = self.qh.clone();
        let global = self.outputs[index].global;
        // What the role needs is checked before the `wl_surface` exists, so
        // a missing prerequisite leaves nothing behind.
        let (surface, role) = match self.mode {
            LockMode::Session => {
                let Some(lock) = &self.lock else { return };
                let surface = self.compositor.create_surface(&qh, global);
                let role = Role::Lock(lock.get_lock_surface(&surface, &self.outputs[index].output, &qh, global));
                (surface, role)
            }
            LockMode::Demo => {
                let Some(shell) = &self.layer_shell else { return };
                let surface = self.compositor.create_surface(&qh, global);
                let layer = shell.get_layer_surface(
                    &surface,
                    Some(&self.outputs[index].output),
                    zwlr_layer_shell_v1::Layer::Overlay,
                    crate::SurfaceRole::Lock.namespace().into(),
                    &qh,
                    global,
                );
                use zwlr_layer_surface_v1::Anchor;
                layer.set_anchor(Anchor::Top | Anchor::Bottom | Anchor::Left | Anchor::Right);
                layer.set_exclusive_zone(-1);
                layer.set_keyboard_interactivity(zwlr_layer_surface_v1::KeyboardInteractivity::Exclusive);
                surface.commit();
                (surface, Role::Layer(layer))
            }
        };
        let (viewport, fractional) = match (&self.viewporter, &self.fractional) {
            (Some(vp), Some(fm)) => (Some(vp.get_viewport(&surface, &qh, ())), Some(fm.get_fractional_scale(&surface, &qh, global))),
            _ => (None, None),
        };
        let buffer_scale = self.outputs[index].scale.max(1);
        self.outputs[index].surface = Some(LockSurface {
            surface,
            role,
            viewport,
            fractional,
            width: 0,
            height: 0,
            configured: false,
            scale120: 0,
            buffer_scale,
            frame_pending: false,
            dirty: true,
            pending_app_redraw: false,
            last_focused: None,
            buffers: Vec::new(),
        });
    }

    fn apply_lock_event(&mut self, event: LockEvent) {
        let (next, action) = self.phase.on(event);
        tracing::debug!("session lock: {:?} + {event:?} → {next:?} ({action:?})", self.phase);
        self.phase = next;
        if let Some(lock) = &self.lock {
            match action {
                LockAction::UnlockAndDestroy => lock.unlock_and_destroy(),
                LockAction::Destroy => lock.destroy(),
                LockAction::None => {}
            }
        }
        if action != LockAction::None {
            self.lock = None;
        }
        if next == LockPhase::Locked {
            self.note_locked();
        }
    }

    /// The lock took effect: the app is told in the loop's next pass. When
    /// every display is already off by then (an idle timer powered them off
    /// before locking), that goes ahead of any later change, so a display
    /// that wakes before the app was told still counts as waking up. A lock
    /// at the desk queues nothing.
    fn note_locked(&mut self) {
        self.locked_notice = true;
        self.pending_display_power = power_at_lock(self.displays_off);
    }

    fn handle_key(&mut self, code: u32) {
        let Some(state) = &self.kb.state else { return };
        let keycode = xkb::Keycode::new(code + EVDEV_XKB_OFFSET);
        let keysym = state.key_get_one_sym(keycode).raw();
        let utf8 = state.key_get_utf8(keycode);
        let ctrl = state.mod_name_is_active(xkb::MOD_NAME_CTRL, xkb::STATE_MODS_EFFECTIVE);
        let alt = state.mod_name_is_active(xkb::MOD_NAME_ALT, xkb::STATE_MODS_EFFECTIVE);
        self.pending_keys.push(KeyInput { keysym, utf8, ctrl, alt });
    }

    fn refresh_keyboard_state(&mut self) {
        let (Some(state), Some(keymap)) = (&self.kb.state, &self.kb.keymap) else { return };
        let caps_lock = state.mod_name_is_active(xkb::MOD_NAME_CAPS, xkb::STATE_MODS_LOCKED);
        let layout = keymap.layout_get_name(state.serialize_layout(xkb::STATE_LAYOUT_EFFECTIVE)).to_string();
        let next = KeyboardState { caps_lock, layout };
        if next != self.kb.shown {
            self.kb.shown = next;
            self.keyboard_changed = true;
        }
    }
}

/// `wp_fractional_scale_v1` reports scales as multiples of 1/120.
const FRACTIONAL_SCALE_DENOMINATOR: u32 = 120;

/// Whether the surface paints through fractional scale + viewporter.
fn uses_fractional_scale(has_viewport: bool, scale120: u32) -> bool {
    has_viewport && scale120 > 0
}

/// Integer buffer scale for the next attach. Fractional mode is always 1.
fn attach_buffer_scale(has_viewport: bool, scale120: u32, buffer_scale: i32) -> i32 {
    if uses_fractional_scale(has_viewport, scale120) { 1 } else { buffer_scale.max(1) }
}

/// Physical pixel size for a logical surface at the given scale path.
fn physical_size_of(width: u32, height: u32, has_viewport: bool, scale120: u32, buffer_scale: i32) -> (u32, u32, f32) {
    if uses_fractional_scale(has_viewport, scale120) {
        let s = scale120 as f32 / FRACTIONAL_SCALE_DENOMINATOR as f32;
        let w = ((width * scale120 + FRACTIONAL_SCALE_DENOMINATOR / 2) / FRACTIONAL_SCALE_DENOMINATOR).max(1);
        let h = ((height * scale120 + FRACTIONAL_SCALE_DENOMINATOR / 2) / FRACTIONAL_SCALE_DENOMINATOR).max(1);
        (w, h, s)
    } else {
        let s = buffer_scale.max(1) as u32;
        (width * s, height * s, s as f32)
    }
}
/// xkb keycodes are evdev codes + 8 (X11 legacy offset).
const EVDEV_XKB_OFFSET: u32 = 8;
/// Shm buffers per lock surface (triple buffering while the compositor
/// holds the others).
const MAX_SHM_BUFFERS: usize = 3;
/// Bytes per pixel of the `ARGB8888` / `ABGR8888` shm buffers.
const BYTES_PER_PIXEL: u32 = 4;
/// Key-repeat defaults until the compositor sends `repeat_info`.
const DEFAULT_REPEAT_RATE_HZ: i32 = 25;
const DEFAULT_REPEAT_DELAY_MS: i32 = 600;

fn new_buffer(shm: &wl_shm::WlShm, qh: &QueueHandle<State>, width: u32, height: u32, abgr: bool) -> Result<ShmBuffer> {
    let stride = width.checked_mul(BYTES_PER_PIXEL).context("lock buffer stride overflow")?;
    let size = u64::from(stride) * u64::from(height);
    let wire = |v: u64| i32::try_from(v).context("lock buffer exceeds the wl_shm size limit");
    let (size_i, width_i, height_i, stride_i) = (wire(size)?, wire(width.into())?, wire(height.into())?, wire(stride.into())?);
    let fd = rustix::fs::memfd_create("mandara-lock", rustix::fs::MemfdFlags::CLOEXEC).context("memfd_create")?;
    rustix::fs::ftruncate(&fd, size).context("ftruncate")?;
    let file = File::from(fd);
    // SAFETY: the memfd is private to this process and the compositor, which
    // only reads it; we never shrink it while mapped.
    let map = unsafe { memmap2::MmapMut::map_mut(&file) }.context("mmap")?;
    let pool = shm.create_pool(file.as_fd(), size_i, qh, ());
    let busy = Arc::new(AtomicBool::new(false));
    let format = if abgr { wl_shm::Format::Abgr8888 } else { wl_shm::Format::Argb8888 };
    let buffer = pool.create_buffer(0, width_i, height_i, stride_i, format, qh, busy.clone());
    pool.destroy();
    Ok(ShmBuffer { buffer, busy, map, _file: file, width, height, pending_repair: Some(DamageRect::full(width, height)) })
}

/// When a repeating key fires after the one due at `due`: one period later,
/// but never in the past. A loop that stalled (a slow draw, a suspended
/// laptop) must not make up the repeats it missed in one burst: that would
/// type extra characters into the password.
fn next_repeat(due: Instant, now: Instant, rate_hz: i32) -> Instant {
    // Integer nanos avoid f32 rounding (1/25 ≠ 40 ms in float), which made
    // the catch-up test fail on aarch64 by a single nanosecond.
    let period = Duration::from_nanos(1_000_000_000 / u64::from(rate_hz.max(1) as u32));
    let next = due + period;
    if next > now { next } else { now + period }
}

/// Swaps the red and blue channels in place only inside `rect`.
///
/// The app paints premultiplied RGBA (`ABGR8888`); compositors that only
/// advertise `ARGB8888` expect BGRA in memory on little-endian hosts.
/// Restricting the swap to `paint_rect` preserves valid BGRA pixels outside
/// `paint_rect` from earlier frames while converting freshly painted RGBA
/// pixels inside `paint_rect` exactly once.
fn swap_rb_rect(frame: &mut [u8], width: u32, height: u32, rect: DamageRect) {
    let r = rect.clamp(width, height);
    if r.is_empty() {
        return;
    }
    let stride = width as usize * BYTES_PER_PIXEL as usize;
    if r.x == 0 && r.width == width {
        let start = r.y as usize * stride;
        let end = (r.y + r.height) as usize * stride;
        frame[start..end].as_chunks_mut::<4>().0.iter_mut().for_each(|px| px.swap(0, 2));
        return;
    }
    let x_off = r.x as usize * BYTES_PER_PIXEL as usize;
    let row_bytes = r.width as usize * BYTES_PER_PIXEL as usize;
    for y in r.y..(r.y + r.height) {
        let row_start = y as usize * stride + x_off;
        frame[row_start..row_start + row_bytes]
            .as_chunks_mut::<4>()
            .0
            .iter_mut()
            .for_each(|px| px.swap(0, 2));
    }
}

/// Backing storage + repair state for one buffer in a multi-buffered surface.
trait DamageSlot {
    fn frame_mut(&mut self) -> &mut [u8];
    fn pending_repair_mut(&mut self) -> &mut Option<DamageRect>;
}

impl DamageSlot for ShmBuffer {
    fn frame_mut(&mut self) -> &mut [u8] {
        &mut self.map
    }

    fn pending_repair_mut(&mut self) -> &mut Option<DamageRect> {
        &mut self.pending_repair
    }
}

/// Paints `buffers[slot]` in place with double/triple-buffered partial damage.
///
/// Double-buffering invariant:
/// - `repair` is `buffers[slot].pending_repair` (or the full buffer when
///   `force_full` is true on configure/scale/focus/lock transitions).
/// - `app.draw_region` returns `current_damage` (what changed relative to the
///   previously committed surface frame) and writes fresh RGBA pixels across
///   `paint_rect = union(current_damage, repair)`.
/// - When `!abgr`, only `paint_rect` is R↔B swapped so untouched pixels
///   outside `paint_rect` retain their valid BGRA bytes from earlier frames.
/// - `buffers[slot].pending_repair` is cleared, and every sibling buffer
///   accumulates `current_damage` into its `pending_repair`.
/// - Returns `current_damage`, which is exact for `wl_surface.damage_buffer`
///   because `buffers[slot]` now matches the new frame everywhere and differs
///   from the previously committed surface buffer only on `current_damage`.
#[expect(clippy::too_many_arguments, reason = "surface buffer pool, dimensions, pixel order and frame clock")]
fn paint_slot<B: DamageSlot>(
    app: &mut dyn LockApp,
    info: &SurfaceInfo,
    buffers: &mut [B],
    slot: usize,
    (width, height): (u32, u32),
    abgr: bool,
    force_full: bool,
    now: Instant,
) -> Result<DamageRect> {
    let full = DamageRect::full(width, height);
    let repair = if force_full {
        Some(full)
    } else {
        buffers[slot].pending_repair_mut().map(|r| r.clamp(width, height)).filter(|r| !r.is_empty())
    };
    let raw_damage = {
        let mut pixmap = tiny_skia::PixmapMut::from_bytes(buffers[slot].frame_mut(), width, height).context("lock buffer size")?;
        app.draw_region(info, &mut pixmap, now, repair).clamp(width, height)
    };
    let current_damage = if force_full { full } else { raw_damage };
    let paint_rect = match repair {
        Some(r) => raw_damage.union(r),
        None => raw_damage,
    }
    .clamp(width, height);
    if !abgr && !paint_rect.is_empty() {
        swap_rb_rect(buffers[slot].frame_mut(), width, height, paint_rect);
    }
    *buffers[slot].pending_repair_mut() = None;
    if !current_damage.is_empty() {
        for (i, buf) in buffers.iter_mut().enumerate() {
            if i == slot {
                continue;
            }
            let pending = buf.pending_repair_mut();
            *pending = Some(match *pending {
                Some(existing) => existing.union(current_damage).clamp(width, height),
                None => current_damage,
            });
        }
    }
    Ok(current_damage)
}

/// Stable output identifier for [`SurfaceInfo::output`]: falls back to the
/// Wayland registry global id when the compositor omits `wl_output.name`
/// (e.g. `wl_output` v1–v3) so identical-resolution unnamed outputs never
/// collide in per-output scene caches.
fn output_surface_name(name: &str, global: u32) -> String {
    if name.is_empty() { format!("wl_output-{global}") } else { name.to_string() }
}

/// Decision made for one configured lock surface on a paint pass.
#[derive(Copy, Clone, Debug, PartialEq, Eq)]
enum SurfacePaintPlan {
    /// Surface is blocked (`frame_pending` or no free buffer) or has no work.
    Skip,
    /// Paint into the acquired buffer; `force_full` is `true` only on
    /// compositor-driven dirty transitions (`configure`, scale, focus, lock).
    Paint { force_full: bool },
}

/// Pure per-output paint scheduling decision extracted from [`drive`] so
/// multi-monitor frame cadence edge cases are unit-testable without a live
/// Wayland server.
///
/// Must be called with `app_wants = app.surface_needs_redraw(&info)` computed
/// *before* checking `frame_pending` or buffer availability so an app redraw
/// request is latched into `pending_app_redraw` even if another output paints
/// and clears app-global dirty state via [`LockApp::drawn`].
fn evaluate_surface_paint(
    dirty: bool,
    pending_app_redraw: &mut bool,
    frame_pending: bool,
    app_wants: bool,
    acquire_buffer: impl FnOnce() -> bool,
) -> SurfacePaintPlan {
    if frame_pending {
        *pending_app_redraw |= app_wants;
        return SurfacePaintPlan::Skip;
    }
    if !(dirty || *pending_app_redraw || app_wants) {
        return SurfacePaintPlan::Skip;
    }
    if !acquire_buffer() {
        *pending_app_redraw |= app_wants;
        return SurfacePaintPlan::Skip;
    }
    SurfacePaintPlan::Paint { force_full: dirty }
}

/// Paints one full surface straight into a single buffer.
#[cfg(test)]
fn paint(app: &mut dyn LockApp, info: &SurfaceInfo, frame: &mut [u8], (width, height): (u32, u32), abgr: bool, now: Instant) -> Result<()> {
    struct Single<'a>(&'a mut [u8], Option<DamageRect>);
    impl DamageSlot for Single<'_> {
        fn frame_mut(&mut self) -> &mut [u8] {
            self.0
        }
        fn pending_repair_mut(&mut self) -> &mut Option<DamageRect> {
            &mut self.1
        }
    }
    let mut slots = [Single(frame, Some(DamageRect::full(width, height)))];
    let _ = paint_slot(app, info, &mut slots, 0, (width, height), abgr, true, now)?;
    Ok(())
}

// ─────────────────────────────── the loop ───────────────────────────────

/// Locks (or previews) and runs until unlocked. In [`LockMode::Session`] an
/// error before the lock request went out means nothing was locked; after it,
/// [`LockError::locked`] says the session may be (or become) locked.
pub fn run(mode: LockMode, app: &mut dyn LockApp) -> Result<LockOutcome, LockError> {
    let (conn, mut queue, mut state, manager) = connect(mode).map_err(|error| LockError { error, locked: false })?;
    drive(&conn, &mut queue, &mut state, manager.as_ref(), app).map_err(|error| LockError { error, locked: state.lock.is_some() })
}

/// Connects, binds what the mode needs and reads the outputs and seats.
fn connect(
    mode: LockMode,
) -> Result<(Connection, wayland_client::EventQueue<State>, State, Option<ext_session_lock_manager_v1::ExtSessionLockManagerV1>)> {
    let conn = Connection::connect_to_env().context("connecting to the Wayland compositor")?;
    let (globals, mut queue) = registry_queue_init::<State>(&conn).context("reading Wayland globals")?;
    let qh = queue.handle();

    let compositor: wl_compositor::WlCompositor = globals.bind(&qh, 4..=6, ()).context("wl_compositor")?;
    let shm: wl_shm::WlShm = globals.bind(&qh, 1..=1, ()).context("wl_shm")?;
    let viewporter = globals.bind::<wp_viewporter::WpViewporter, _, _>(&qh, 1..=1, ()).ok();
    let fractional = globals.bind::<wp_fractional_scale_manager_v1::WpFractionalScaleManagerV1, _, _>(&qh, 1..=1, ()).ok();
    let output_power = globals.bind::<zwlr_output_power_manager_v1::ZwlrOutputPowerManagerV1, _, _>(&qh, 1..=1, ()).ok();
    let (manager, layer_shell) = match mode {
        LockMode::Session => {
            let manager: ext_session_lock_manager_v1::ExtSessionLockManagerV1 =
                globals.bind(&qh, 1..=1, ()).context("the compositor does not support ext-session-lock-v1")?;
            (Some(manager), None)
        }
        LockMode::Demo => {
            let shell: zwlr_layer_shell_v1::ZwlrLayerShellV1 = globals.bind(&qh, 1..=4, ()).context("zwlr_layer_shell_v1")?;
            (None, Some(shell))
        }
    };

    let mut state = State {
        mode,
        qh: qh.clone(),
        compositor,
        shm,
        abgr: false,
        layer_shell,
        lock: None,
        viewporter,
        fractional,
        output_power,
        outputs: Vec::new(),
        seats: Vec::new(),
        kb: Keyboard { rate: DEFAULT_REPEAT_RATE_HZ, delay: DEFAULT_REPEAT_DELAY_MS, ..Default::default() },
        focus: None,
        phase: LockPhase::Pending,
        displays_off: false,
        pending_display_power: Vec::new(),
        pending_keys: Vec::new(),
        keyboard_changed: false,
        locked_notice: false,
        closed: false,
        pointer_activity: false,
    };
    globals.contents().with_list(|list| {
        for g in list {
            match g.interface.as_str() {
                "wl_output" => {
                    let output = globals.registry().bind::<wl_output::WlOutput, _, _>(g.name, g.version.min(4), &qh, g.name);
                    state.outputs.push(Output { global: g.name, output, name: String::new(), scale: 1, surface: None, power: None, watch: PowerWatch::default() });
                }
                "wl_seat" => {
                    let seat = globals.registry().bind::<wl_seat::WlSeat, _, _>(g.name, g.version.min(7), &qh, ());
                    state.seats.push(Seat::new(g.name, seat));
                }
                _ => {}
            }
        }
    });
    for i in 0..state.outputs.len() {
        state.attach_output_power(i);
    }
    // Output names / scales, shm formats and initial output power modes
    // before the first surface.
    queue.roundtrip(&mut state).context("Wayland roundtrip")?;
    state.displays_off = aggregate_displays_off(state.outputs.iter().map(|o| o.watch.on));
    Ok((conn, queue, state, manager))
}

/// Asks for the lock, paints and handles input until the lock is over.
fn drive(
    conn: &Connection,
    queue: &mut wayland_client::EventQueue<State>,
    state: &mut State,
    manager: Option<&ext_session_lock_manager_v1::ExtSessionLockManagerV1>,
    app: &mut dyn LockApp,
) -> Result<LockOutcome> {
    let (mode, qh) = (state.mode, state.qh.clone());
    if let Some(manager) = manager {
        state.lock = Some(manager.lock(&qh, ()));
    } else {
        // Demo: "locked" right away.
        state.phase = LockPhase::Locked;
        state.note_locked();
    }
    for i in 0..state.outputs.len() {
        state.ensure_surface(i);
    }
    queue.roundtrip(state).context("Wayland roundtrip")?;

    let mut outcome = LockOutcome::Unlocked;
    loop {
        queue.dispatch_pending(state).context("Wayland dispatch")?;
        for i in 0..state.outputs.len() {
            state.ensure_surface(i);
        }
        if state.locked_notice {
            state.locked_notice = false;
            app.locked();
            // The app may paint something else now (the real look replaces
            // the plain backdrop shown while the lock was pending): repaint
            // every surface, not only the first the loop gets to.
            for out in &mut state.outputs {
                if let Some(s) = out.surface.as_mut() {
                    s.dirty = true;
                }
            }
        }
        if state.keyboard_changed {
            state.keyboard_changed = false;
            app.keyboard(&state.kb.shown);
        }
        let now = Instant::now();
        // Auto-repeat.
        if let Some((code, at)) = state.kb.repeat
            && now >= at
            && state.kb.rate > 0
        {
            state.kb.repeat = Some((code, next_repeat(at, now, state.kb.rate)));
            state.handle_key(code);
        }
        for key in std::mem::take(&mut state.pending_keys) {
            app.key(key);
        }
        if std::mem::take(&mut state.pointer_activity) {
            app.pointer_activity();
        }
        for power in std::mem::take(&mut state.pending_display_power) {
            app.display_power(power);
        }

        state.retry_output_power(now);

        match app.update(now) {
            AppControl::Continue => {}
            AppControl::Unlock => match mode {
                LockMode::Session => state.apply_lock_event(LockEvent::AuthSucceeded),
                LockMode::Demo => state.phase = LockPhase::Unlocked,
            },
            AppControl::Exit => match mode {
                LockMode::Session => state.apply_lock_event(LockEvent::ExitRequested),
                LockMode::Demo => state.phase = LockPhase::Unlocked,
            },
        }
        if state.closed && mode == LockMode::Demo {
            state.phase = LockPhase::Unlocked;
        }
        match state.phase {
            LockPhase::Denied => {
                let _ = conn.flush();
                bail!("the compositor refused to lock the session (is another screen locker running?)");
            }
            LockPhase::Ended => {
                outcome = LockOutcome::EndedByCompositor;
                break;
            }
            LockPhase::Unlocked => break,
            _ => {}
        }

        // Paint.
        let focus = state.focus.or_else(|| state.outputs.first().map(|o| o.global));
        let (shm, abgr) = (state.shm.clone(), state.abgr);
        let mut painted = false;
        for out in &mut state.outputs {
            let focused = Some(out.global) == focus;
            let Some(s) = out.surface.as_mut() else { continue };
            if s.last_focused != Some(focused) {
                s.last_focused = Some(focused);
                s.dirty = true;
            }
            if !s.configured || s.width == 0 || s.height == 0 {
                continue;
            }
            let (pw, ph, scale) = s.physical_size();
            let info = SurfaceInfo {
                output: output_surface_name(&out.name, out.global),
                width: s.width,
                height: s.height,
                scale,
                focused,
            };
            let app_wants = app.surface_needs_redraw(&info);
            let mut slot = None;
            let mut alloc_err = None;
            let plan = evaluate_surface_paint(s.dirty, &mut s.pending_app_redraw, s.frame_pending, app_wants, || {
                s.buffers.retain(|b| b.width == pw && b.height == ph || b.busy.load(Ordering::Acquire));
                match s.buffers.iter().position(|b| !b.busy.load(Ordering::Acquire) && b.width == pw && b.height == ph) {
                    Some(i) => {
                        slot = Some(i);
                        true
                    }
                    None if s.buffers.len() < MAX_SHM_BUFFERS => match new_buffer(&shm, &qh, pw, ph, abgr) {
                        Ok(buf) => {
                            s.buffers.push(buf);
                            slot = Some(s.buffers.len() - 1);
                            true
                        }
                        Err(err) => {
                            alloc_err = Some(err);
                            false
                        }
                    },
                    None => false,
                }
            });
            if let Some(err) = alloc_err {
                return Err(err);
            }
            let SurfacePaintPlan::Paint { force_full } = plan else { continue };
            let slot = slot.expect("acquired buffer slot");
            // Capture scale/destination before the buffer borrow.
            let attach_scale = s.attach_buffer_scale();
            let dest = s.uses_fractional_scale().then_some((s.width as i32, s.height as i32));
            let damage = paint_slot(app, &info, &mut s.buffers, slot, (pw, ph), abgr, force_full, now)?;
            let buf = &s.buffers[slot];
            buf.busy.store(true, Ordering::Release);
            // Always re-assert buffer scale: a paint before `PreferredScale`
            // may have set the integer factor; fractional mode must reset to 1.
            s.surface.set_buffer_scale(attach_scale);
            if let (Some(vp), Some((w, h))) = (s.viewport.as_ref(), dest) {
                vp.set_destination(w, h);
            }
            s.surface.attach(Some(&buf.buffer), 0, 0);
            if let Some((x, y, w, h)) = damage.to_wayland() {
                s.surface.damage_buffer(x, y, w, h);
            }
            s.surface.frame(&qh, out.global);
            s.frame_pending = true;
            s.surface.commit();
            s.dirty = false;
            s.pending_app_redraw = false;
            painted = true;
        }
        if painted {
            app.drawn();
        }
        conn.flush().context("Wayland flush")?;

        // Sleep until Wayland input, a repeat, or the app's next wakeup.
        let mut timeout = app.next_wakeup(Instant::now());
        if let Some((_, at)) = state.kb.repeat {
            timeout = timeout.min(at.saturating_duration_since(Instant::now()));
        }
        if let Some(at) = state.outputs.iter().filter_map(|out| out.watch.retry).min() {
            timeout = timeout.min(at.saturating_duration_since(Instant::now()));
        }
        if let Some(guard) = queue.prepare_read() {
            let fd = guard.connection_fd();
            let wake = app.wake_fd();
            let mut wl_only = [rustix::event::PollFd::new(&fd, rustix::event::PollFlags::IN)];
            let mut both;
            let fds: &mut [rustix::event::PollFd<'_>] = match &wake {
                Some(wake_fd) => {
                    both = [
                        rustix::event::PollFd::new(&fd, rustix::event::PollFlags::IN),
                        rustix::event::PollFd::new(wake_fd, rustix::event::PollFlags::IN),
                    ];
                    &mut both
                }
                None => &mut wl_only,
            };
            let ts = rustix::event::Timespec { tv_sec: timeout.as_secs() as i64, tv_nsec: timeout.subsec_nanos() as i64 };
            match rustix::event::poll(fds, Some(&ts)) {
                Ok(n) if n > 0 => {
                    if !fds[0].revents().is_empty() {
                        if let Err(err) = guard.read() {
                            // WouldBlock is fine; anything else is fatal.
                            if !matches!(err, wayland_client::backend::WaylandError::Io(ref e) if e.kind() == std::io::ErrorKind::WouldBlock) {
                                return Err(err).context("reading Wayland events");
                            }
                        }
                    } else {
                        // Only the app's wake fd fired; release the Wayland
                        // read guard so `app.update` runs immediately.
                        drop(guard);
                    }
                }
                Ok(_) => drop(guard),
                Err(rustix::io::Errno::INTR) => drop(guard),
                Err(err) => return Err(err).context("poll"),
            }
        }
    }

    // Tear down (the lock object is already gone).
    for out in &mut state.outputs {
        if let Some(power) = out.power.take() {
            power.destroy();
        }
        if let Some(s) = out.surface.take() {
            s.destroy();
        }
    }
    let _ = queue.roundtrip(state);
    Ok(outcome)
}

// ─────────────────────────────── dispatch ───────────────────────────────

impl Dispatch<wl_registry::WlRegistry, GlobalListContents> for State {
    fn event(state: &mut Self, registry: &wl_registry::WlRegistry, event: wl_registry::Event, _: &GlobalListContents, _: &Connection, qh: &QueueHandle<Self>) {
        match event {
            wl_registry::Event::Global { name, interface, version } if interface == "wl_output" => {
                let output = registry.bind::<wl_output::WlOutput, _, _>(name, version.min(4), qh, name);
                let idx = state.outputs.len();
                state.outputs.push(Output { global: name, output, name: String::new(), scale: 1, surface: None, power: None, watch: PowerWatch::default() });
                state.attach_output_power(idx);
                // When the compositor exposes wlr-output-power, wait for this
                // output's initial `Mode` event so a powered-off hotplug does
                // not flash a spurious `DisplayPower::On` first.
                if state.output_power.is_none() {
                    state.sync_display_power();
                }
            }
            wl_registry::Event::Global { name, interface, version } if interface == "wl_seat" => {
                state.seats.push(Seat::new(name, registry.bind::<wl_seat::WlSeat, _, _>(name, version.min(7), qh, ())));
            }
            wl_registry::Event::GlobalRemove { name } => {
                if let Some(i) = state.seats.iter().position(|s| s.global == name) {
                    // The held key can no longer be released: stop repeating it.
                    if state.seats.remove(i).release() {
                        state.kb.repeat = None;
                    }
                }
                if let Some(i) = state.outputs.iter().position(|o| o.global == name) {
                    let mut out = state.outputs.remove(i);
                    if let Some(power) = out.power.take() {
                        power.destroy();
                    }
                    if let Some(s) = out.surface.take() {
                        s.destroy();
                    }
                    if out.output.version() >= 3 {
                        out.output.release();
                    }
                    if state.focus == Some(name) {
                        state.focus = None;
                    }
                    state.sync_display_power_after_removal();
                }
            }
            _ => {}
        }
    }
}

impl Dispatch<wl_output::WlOutput, u32> for State {
    fn event(state: &mut Self, _: &wl_output::WlOutput, event: wl_output::Event, global: &u32, _: &Connection, _: &QueueHandle<Self>) {
        let Some(out) = state.output_mut(*global) else { return };
        match event {
            wl_output::Event::Name { name } => out.name = name,
            wl_output::Event::Scale { factor } => {
                out.scale = factor;
                if let Some(s) = out.surface.as_mut()
                    && s.fractional.is_none()
                    && s.surface.version() < 6
                {
                    s.buffer_scale = factor;
                    s.dirty = true;
                }
            }
            _ => {}
        }
    }
}

impl Dispatch<wl_shm::WlShm, ()> for State {
    fn event(state: &mut Self, _: &wl_shm::WlShm, event: wl_shm::Event, _: &(), _: &Connection, _: &QueueHandle<Self>) {
        if let wl_shm::Event::Format { format: WEnum::Value(wl_shm::Format::Abgr8888) } = event {
            state.abgr = true;
        }
    }
}

impl Dispatch<wl_buffer::WlBuffer, Arc<AtomicBool>> for State {
    fn event(_: &mut Self, _: &wl_buffer::WlBuffer, event: wl_buffer::Event, busy: &Arc<AtomicBool>, _: &Connection, _: &QueueHandle<Self>) {
        if let wl_buffer::Event::Release = event {
            busy.store(false, Ordering::Release);
        }
    }
}

impl Dispatch<wl_surface::WlSurface, u32> for State {
    fn event(state: &mut Self, _: &wl_surface::WlSurface, event: wl_surface::Event, global: &u32, _: &Connection, _: &QueueHandle<Self>) {
        if let wl_surface::Event::PreferredBufferScale { factor } = event
            && let Some(s) = state.surface_mut(*global)
            // Fractional mode ignores `buffer_scale` once `scale120 > 0`; until
            // then the integer preference is the attach fallback.
            && s.buffer_scale != factor
        {
            s.buffer_scale = factor;
            s.dirty = true;
        }
    }
}

impl Dispatch<wl_callback::WlCallback, u32> for State {
    fn event(state: &mut Self, _: &wl_callback::WlCallback, event: wl_callback::Event, global: &u32, _: &Connection, _: &QueueHandle<Self>) {
        if let wl_callback::Event::Done { .. } = event
            && let Some(s) = state.surface_mut(*global)
        {
            s.frame_pending = false;
        }
    }
}

impl Dispatch<ext_session_lock_v1::ExtSessionLockV1, ()> for State {
    fn event(state: &mut Self, _: &ext_session_lock_v1::ExtSessionLockV1, event: ext_session_lock_v1::Event, _: &(), _: &Connection, _: &QueueHandle<Self>) {
        match event {
            ext_session_lock_v1::Event::Locked => state.apply_lock_event(LockEvent::Locked),
            ext_session_lock_v1::Event::Finished => state.apply_lock_event(LockEvent::Finished),
            _ => {}
        }
    }
}

impl Dispatch<ext_session_lock_surface_v1::ExtSessionLockSurfaceV1, u32> for State {
    fn event(
        state: &mut Self,
        lock_surface: &ext_session_lock_surface_v1::ExtSessionLockSurfaceV1,
        event: ext_session_lock_surface_v1::Event,
        global: &u32,
        _: &Connection,
        _: &QueueHandle<Self>,
    ) {
        if let ext_session_lock_surface_v1::Event::Configure { serial, width, height } = event {
            lock_surface.ack_configure(serial);
            if let Some(s) = state.surface_mut(*global) {
                s.width = width;
                s.height = height;
                s.configured = true;
                s.dirty = true;
            }
        }
    }
}

impl Dispatch<zwlr_layer_surface_v1::ZwlrLayerSurfaceV1, u32> for State {
    fn event(
        state: &mut Self,
        layer: &zwlr_layer_surface_v1::ZwlrLayerSurfaceV1,
        event: zwlr_layer_surface_v1::Event,
        global: &u32,
        _: &Connection,
        _: &QueueHandle<Self>,
    ) {
        match event {
            zwlr_layer_surface_v1::Event::Configure { serial, width, height } => {
                layer.ack_configure(serial);
                if let Some(s) = state.surface_mut(*global) {
                    s.width = width;
                    s.height = height;
                    s.configured = true;
                    s.dirty = true;
                }
            }
            zwlr_layer_surface_v1::Event::Closed => state.closed = true,
            _ => {}
        }
    }
}

impl Dispatch<wp_fractional_scale_v1::WpFractionalScaleV1, u32> for State {
    fn event(state: &mut Self, _: &wp_fractional_scale_v1::WpFractionalScaleV1, event: wp_fractional_scale_v1::Event, global: &u32, _: &Connection, _: &QueueHandle<Self>) {
        if let wp_fractional_scale_v1::Event::PreferredScale { scale } = event
            && let Some(s) = state.surface_mut(*global)
            && s.scale120 != scale
        {
            s.scale120 = scale;
            s.dirty = true;
        }
    }
}

impl Dispatch<wl_seat::WlSeat, ()> for State {
    fn event(state: &mut Self, seat: &wl_seat::WlSeat, event: wl_seat::Event, _: &(), _: &Connection, qh: &QueueHandle<Self>) {
        if let wl_seat::Event::Capabilities { capabilities: WEnum::Value(caps) } = event
            && let Some(entry) = state.seats.iter_mut().find(|s| s.seat == *seat)
        {
            if !caps.contains(wl_seat::Capability::Keyboard) && entry.release_keyboard() {
                state.kb.repeat = None;
            } else if caps.contains(wl_seat::Capability::Keyboard) && entry.keyboard.is_none() {
                entry.keyboard = Some(seat.get_keyboard(qh, ()));
            }
            if !caps.contains(wl_seat::Capability::Pointer) {
                entry.release_pointer();
            } else if entry.pointer.is_none() {
                entry.pointer = Some(seat.get_pointer(qh, ()));
            }
        }
    }
}

impl Dispatch<wl_keyboard::WlKeyboard, ()> for State {
    fn event(state: &mut Self, _: &wl_keyboard::WlKeyboard, event: wl_keyboard::Event, _: &(), _: &Connection, _: &QueueHandle<Self>) {
        match event {
            wl_keyboard::Event::Keymap { format: WEnum::Value(wl_keyboard::KeymapFormat::XkbV1), fd, size } => {
                let context = state.kb.context.get_or_insert_with(|| xkb::Context::new(xkb::CONTEXT_NO_FLAGS));
                // SAFETY: the compositor hands us a readable keymap fd of `size` bytes.
                match unsafe { xkb::Keymap::new_from_fd(context, fd, size as usize, xkb::KEYMAP_FORMAT_TEXT_V1, xkb::KEYMAP_COMPILE_NO_FLAGS) } {
                    Ok(Some(keymap)) => {
                        state.kb.state = Some(xkb::State::new(&keymap));
                        state.kb.keymap = Some(keymap);
                        state.refresh_keyboard_state();
                    }
                    Ok(None) => tracing::warn!("lock: the compositor sent an unusable keymap"),
                    Err(err) => tracing::warn!("lock: mapping the keymap failed: {err}"),
                }
            }
            wl_keyboard::Event::Enter { surface, .. } => {
                state.focus = surface.data::<u32>().copied();
            }
            wl_keyboard::Event::Leave { .. } => state.kb.repeat = None,
            wl_keyboard::Event::Key { key, state: WEnum::Value(key_state), .. } => match key_state {
                wl_keyboard::KeyState::Pressed => {
                    state.handle_key(key);
                    let repeats = state.kb.keymap.as_ref().is_some_and(|k| k.key_repeats(xkb::Keycode::new(key + EVDEV_XKB_OFFSET)));
                    state.kb.repeat = (repeats && state.kb.rate > 0).then(|| (key, Instant::now() + Duration::from_millis(state.kb.delay.max(0) as u64)));
                }
                _ => {
                    if state.kb.repeat.is_some_and(|(k, _)| k == key) {
                        state.kb.repeat = None;
                    }
                }
            },
            wl_keyboard::Event::Modifiers { mods_depressed, mods_latched, mods_locked, group, .. } => {
                if let Some(s) = state.kb.state.as_mut() {
                    s.update_mask(mods_depressed, mods_latched, mods_locked, 0, 0, group);
                }
                state.refresh_keyboard_state();
            }
            wl_keyboard::Event::RepeatInfo { rate, delay } => {
                state.kb.rate = rate;
                state.kb.delay = delay;
            }
            _ => {}
        }
    }
}

impl Dispatch<wl_pointer::WlPointer, ()> for State {
    fn event(state: &mut Self, pointer: &wl_pointer::WlPointer, event: wl_pointer::Event, _: &(), _: &Connection, _: &QueueHandle<Self>) {
        match event {
            // Hide the cursor over the lock screen.
            wl_pointer::Event::Enter { serial, .. } => pointer.set_cursor(serial, None, 0, 0),
            wl_pointer::Event::Motion { .. } | wl_pointer::Event::Button { .. } => state.pointer_activity = true,
            _ => {}
        }
    }
}

impl Dispatch<zwlr_output_power_v1::ZwlrOutputPowerV1, u32> for State {
    fn event(state: &mut Self, power: &zwlr_output_power_v1::ZwlrOutputPowerV1, event: zwlr_output_power_v1::Event, global: &u32, _: &Connection, _: &QueueHandle<Self>) {
        match event {
            zwlr_output_power_v1::Event::Mode { mode: WEnum::Value(mode) } => {
                if let Some(out) = state.output_mut(*global) {
                    out.watch.mode(mode == zwlr_output_power_v1::Mode::On);
                }
                state.sync_display_power();
            }
            zwlr_output_power_v1::Event::Failed => {
                if let Some(out) = state.output_mut(*global) {
                    out.power = None;
                    out.watch.failed(Instant::now());
                }
                power.destroy();
                // An output that already reported a mode keeps it, so this
                // changes nothing for it: no false `DisplayPower::On` when
                // wlroots sends `Failed` right before `GlobalRemove` (a
                // sleeping DisplayPort output drops HPD), and no false `Off`
                // while another display sleeps. A newly plugged-in output
                // that fails before any mode counts as on.
                state.sync_display_power();
            }
            _ => {}
        }
    }
}

macro_rules! ignore_events {
    ($($ty:ty),* $(,)?) => {$(
        impl Dispatch<$ty, ()> for State {
            fn event(_: &mut Self, _: &$ty, _: <$ty as Proxy>::Event, _: &(), _: &Connection, _: &QueueHandle<Self>) {}
        }
    )*};
}

ignore_events!(
    wl_compositor::WlCompositor,
    wl_shm_pool::WlShmPool,
    ext_session_lock_manager_v1::ExtSessionLockManagerV1,
    zwlr_layer_shell_v1::ZwlrLayerShellV1,
    zwlr_output_power_manager_v1::ZwlrOutputPowerManagerV1,
    wp_viewporter::WpViewporter,
    wp_viewport::WpViewport,
    wp_fractional_scale_manager_v1::WpFractionalScaleManagerV1,
);

#[cfg(test)]
mod tests {
    use super::*;
    use LockAction as A;
    use LockEvent as E;
    use LockPhase as P;

    fn run_events(events: &[LockEvent]) -> (LockPhase, Vec<LockAction>) {
        let mut phase = P::Pending;
        let mut actions = Vec::new();
        for e in events {
            let (next, action) = phase.on(*e);
            phase = next;
            actions.push(action);
        }
        (phase, actions)
    }

    #[test]
    fn deferred_keyboard_loading_preserves_state_and_compose() {
        let context = xkb::Context::new(xkb::CONTEXT_NO_FLAGS);
        let keymap = xkb::Keymap::new_from_names(&context, "", "", "us", "", None, xkb::KEYMAP_COMPILE_NO_FLAGS).unwrap();
        let mut state = xkb::State::new(&keymap);
        const EVDEV_A: u32 = 30;
        let key = xkb::Keycode::new(EVDEV_A + EVDEV_XKB_OFFSET);
        assert_eq!(state.key_get_utf8(key), "a");
        let caps = keymap.mod_get_index(xkb::MOD_NAME_CAPS);
        state.update_mask(0, 0, 1 << caps, 0, 0, 0);
        assert_eq!(state.key_get_utf8(key), "A");

        let table = xkb::compose::Table::new_from_buffer(&context,
            "<dead_acute> <e> : \"é\" U00E9\n", "C", xkb::compose::FORMAT_TEXT_V1, xkb::compose::COMPILE_NO_FLAGS).unwrap();
        let mut compose = xkb::compose::State::new(&table, xkb::compose::STATE_NO_FLAGS);
        for key in ["dead_acute", "e"] { compose.feed(xkb::keysym_from_name(key, xkb::KEYSYM_NO_FLAGS)); }
        assert_eq!(compose.status(), xkb::compose::Status::Composed);
        assert_eq!(compose.utf8().as_deref(), Some("é"));
    }

    #[test]
    fn normal_lock_then_unlock() {
        let (phase, actions) = run_events(&[E::Locked, E::AuthSucceeded]);
        assert_eq!(phase, P::Unlocked);
        assert_eq!(actions, vec![A::None, A::UnlockAndDestroy]);
        assert!(phase.is_terminal());
    }

    #[test]
    fn refused_lock_destroys_without_unlock() {
        let (phase, actions) = run_events(&[E::Finished]);
        assert_eq!(phase, P::Denied);
        assert_eq!(actions, vec![A::Destroy]);
    }

    #[test]
    fn early_success_waits_for_locked_before_unlocking() {
        // unlock_and_destroy before `locked` is a protocol error.
        let (phase, actions) = run_events(&[E::AuthSucceeded, E::Locked]);
        assert_eq!(phase, P::Unlocked);
        assert_eq!(actions, vec![A::None, A::UnlockAndDestroy]);
        let (phase, actions) = run_events(&[E::AuthSucceeded, E::Finished]);
        assert_eq!(phase, P::Denied);
        assert_eq!(actions, vec![A::None, A::Destroy]);
    }

    #[test]
    fn exit_requests_never_leave_a_lock() {
        for prefix in [&[][..], &[E::Locked][..], &[E::AuthSucceeded][..]] {
            let mut events = prefix.to_vec();
            events.push(E::ExitRequested);
            let (phase, actions) = run_events(&events);
            assert!(!phase.is_terminal(), "{prefix:?} + exit must stay locked");
            assert_eq!(*actions.last().unwrap(), A::None);
        }
    }

    #[test]
    fn compositor_ending_a_confirmed_lock_destroys_plainly() {
        let (phase, actions) = run_events(&[E::Locked, E::Finished]);
        assert_eq!(phase, P::Ended);
        assert_eq!(actions, vec![A::None, A::Destroy]);
        // Terminal phases ignore everything afterwards.
        assert_eq!(P::Ended.on(E::AuthSucceeded), (P::Ended, A::None));
        assert_eq!(P::Unlocked.on(E::Finished), (P::Unlocked, A::None));
    }

    #[test]
    fn key_repeat_never_catches_up_after_a_stall() {
        let start = Instant::now();
        let period = Duration::from_millis(40);
        // On time: the next repeat follows one period after the one due.
        assert_eq!(next_repeat(start, start + Duration::from_millis(1), 25), start + period);
        // A second-long stall: the next repeat is a period from now, not a
        // burst of the 25 repeats that were due meanwhile.
        let late = start + Duration::from_secs(1);
        let next = next_repeat(start, late, 25);
        assert!(next > late && next <= late + period, "next repeat {:?} after the stall", next - late);
    }

    /// One colour everywhere, over whatever the last frame left.
    struct Flat;
    impl LockApp for Flat {
        fn key(&mut self, _: KeyInput) {}
        fn update(&mut self, _: Instant) -> AppControl {
            AppControl::Continue
        }
        fn needs_redraw(&self) -> bool {
            true
        }
        fn draw(&mut self, _: &SurfaceInfo, pixmap: &mut tiny_skia::PixmapMut<'_>, _: Instant) {
            pixmap.fill(tiny_skia::Color::from_rgba8(1, 2, 3, 255));
        }
        fn next_wakeup(&self, _: Instant) -> Duration {
            Duration::ZERO
        }
    }

    #[test]
    fn frames_are_painted_in_place_in_the_buffers_channel_order() {
        let info = SurfaceInfo { output: String::new(), width: 2, height: 1, scale: 1.0, focused: true };
        let mut frame = [9; 8];
        paint(&mut Flat, &info, &mut frame, (2, 1), false, Instant::now()).unwrap();
        assert_eq!(frame, [3, 2, 1, 255, 3, 2, 1, 255], "RGBA → BGRA");
        paint(&mut Flat, &info, &mut frame, (2, 1), true, Instant::now()).unwrap();
        assert_eq!(frame, [1, 2, 3, 255, 1, 2, 3, 255], "ABGR8888 is RGBA");
        assert!(paint(&mut Flat, &info, &mut frame, (3, 1), true, Instant::now()).is_err(), "a buffer of another size");
    }

    struct MemSlot {
        bytes: Vec<u8>,
        pending_repair: Option<DamageRect>,
    }

    impl MemSlot {
        fn new(width: u32, height: u32) -> Self {
            Self {
                bytes: vec![0xAA; (width * height * BYTES_PER_PIXEL) as usize],
                pending_repair: Some(DamageRect::full(width, height)),
            }
        }
    }

    impl DamageSlot for MemSlot {
        fn frame_mut(&mut self) -> &mut [u8] {
            &mut self.bytes
        }

        fn pending_repair_mut(&mut self) -> &mut Option<DamageRect> {
            &mut self.pending_repair
        }
    }

    /// Test app that keeps a static background colour plus one moving 2×2
    /// marker painted with `draw_region`, allowing exact verification of
    /// double-buffered partial damage and partial BGRA swapping.
    struct MovingMarker {
        bg: [u8; 4],
        marker: DamageRect,
        prev_marker: Option<DamageRect>,
        fg: [u8; 4],
        focus_only: bool,
        full_draws: usize,
        partial_draws: usize,
    }

    impl MovingMarker {
        fn paint_rect_into(
            &self,
            pixmap: &mut tiny_skia::PixmapMut<'_>,
            rect: DamageRect,
        ) {
            let w = pixmap.width();
            let h = pixmap.height();
            let r = rect.clamp(w, h);
            let data = pixmap.data_mut();
            for y in r.y..(r.y + r.height) {
                for x in r.x..(r.x + r.width) {
                    let in_marker = x >= self.marker.x
                        && x < self.marker.x + self.marker.width
                        && y >= self.marker.y
                        && y < self.marker.y + self.marker.height;
                    let px = if in_marker { self.fg } else { self.bg };
                    let off = ((y * w + x) * BYTES_PER_PIXEL) as usize;
                    data[off..off + 4].copy_from_slice(&px);
                }
            }
        }

        fn expected_frame(&self, width: u32, height: u32, abgr: bool) -> Vec<u8> {
            let mut out = vec![0u8; (width * height * BYTES_PER_PIXEL) as usize];
            {
                let mut pm = tiny_skia::PixmapMut::from_bytes(&mut out, width, height).unwrap();
                self.paint_rect_into(&mut pm, DamageRect::full(width, height));
            }
            if !abgr {
                swap_rb_rect(&mut out, width, height, DamageRect::full(width, height));
            }
            out
        }
    }

    impl LockApp for MovingMarker {
        fn key(&mut self, _: KeyInput) {}
        fn update(&mut self, _: Instant) -> AppControl {
            AppControl::Continue
        }
        fn needs_redraw(&self) -> bool {
            true
        }
        fn surface_needs_redraw(&self, surface: &SurfaceInfo) -> bool {
            !self.focus_only || surface.focused
        }
        fn draw(&mut self, _: &SurfaceInfo, pixmap: &mut tiny_skia::PixmapMut<'_>, _: Instant) {
            self.full_draws += 1;
            let full = DamageRect::full(pixmap.width(), pixmap.height());
            self.paint_rect_into(pixmap, full);
            self.prev_marker = Some(self.marker);
        }
        fn draw_region(
            &mut self,
            _: &SurfaceInfo,
            pixmap: &mut tiny_skia::PixmapMut<'_>,
            _: Instant,
            repair: Option<DamageRect>,
        ) -> DamageRect {
            let full = DamageRect::full(pixmap.width(), pixmap.height());
            let current_damage = match self.prev_marker {
                Some(prev) => self.marker.union(prev),
                None => full,
            };
            let paint_rect = match repair {
                Some(r) => current_damage.union(r),
                None => current_damage,
            }
            .clamp(pixmap.width(), pixmap.height());
            if paint_rect == full {
                self.full_draws += 1;
            } else {
                self.partial_draws += 1;
            }
            self.paint_rect_into(pixmap, paint_rect);
            self.prev_marker = Some(self.marker);
            current_damage
        }
        fn next_wakeup(&self, _: Instant) -> Duration {
            Duration::ZERO
        }
    }

    #[test]
    fn damage_rect_operations_clamp_union_and_convert() {
        let a = DamageRect { x: 4, y: 6, width: 10, height: 8 };
        let b = DamageRect { x: 10, y: 2, width: 12, height: 6 };
        assert_eq!(a.union(b), DamageRect { x: 4, y: 2, width: 18, height: 12 });
        assert_eq!(a.union(DamageRect::EMPTY), a);
        assert_eq!(DamageRect::EMPTY.union(b), b);
        assert!(a.intersects(b));
        assert!(!a.intersects(DamageRect { x: 14, y: 6, width: 4, height: 4 }));
        assert!(a.union(b).contains(a));
        assert!(a.union(b).contains(b));
        assert_eq!(b.clamp(16, 10), DamageRect { x: 10, y: 2, width: 6, height: 6 });
        assert_eq!(DamageRect { x: 20, y: 0, width: 5, height: 5 }.clamp(16, 10), DamageRect::EMPTY);
        assert_eq!(DamageRect::from_f32_bounds(-2.3, 1.2, 5.1, 8.9, 10, 10), DamageRect { x: 0, y: 1, width: 6, height: 8 });
        assert_eq!(DamageRect::EMPTY.to_wayland(), None);
        assert_eq!(a.to_wayland(), Some((4, 6, 10, 8)));
    }

    #[test]
    fn double_buffered_partial_damage_and_bgra_swap_leave_zero_stale_pixels() {
        let (w, h) = (16u32, 12u32);
        let info = SurfaceInfo { output: "DP-1".into(), width: w, height: h, scale: 1.0, focused: true };
        for abgr in [false, true] {
            let mut app = MovingMarker {
                bg: [10, 40, 200, 255],
                marker: DamageRect { x: 1, y: 1, width: 2, height: 2 },
                prev_marker: None,
                fg: [240, 20, 50, 255],
                focus_only: false,
                full_draws: 0,
                partial_draws: 0,
            };
            let mut buffers = vec![MemSlot::new(w, h), MemSlot::new(w, h)];
            let now = Instant::now();

            let positions = [
                DamageRect { x: 1, y: 1, width: 2, height: 2 },
                DamageRect { x: 5, y: 2, width: 2, height: 2 },
                DamageRect { x: 11, y: 7, width: 3, height: 2 },
                DamageRect { x: 2, y: 8, width: 2, height: 3 },
                DamageRect { x: 7, y: 4, width: 2, height: 2 },
                DamageRect { x: 7, y: 4, width: 2, height: 2 },
            ];
            for (frame_idx, pos) in positions.into_iter().enumerate() {
                app.marker = pos;
                let slot = frame_idx % 2;
                let damage = paint_slot(&mut app, &info, &mut buffers, slot, (w, h), abgr, false, now).unwrap();
                assert_eq!(buffers[slot].pending_repair, None);
                assert_eq!(
                    buffers[slot].bytes,
                    app.expected_frame(w, h, abgr),
                    "frame {frame_idx} (abgr={abgr}) diverged from full reference render"
                );
                if frame_idx >= 2 {
                    assert!(damage.width < w && damage.height < h, "frame {frame_idx} should emit partial damage, got {damage:?}");
                }
            }
            // Buffer 0 and 1 each did 1 initial full draw; the remaining 4 frames were partial.
            assert_eq!(app.full_draws, 2);
            assert_eq!(app.partial_draws, 4);

            // Simulate buffer recreation after a resize: fresh slot has pending_repair = full.
            let (rw, rh) = (20u32, 14u32);
            let resized_info = SurfaceInfo { output: "DP-1".into(), width: rw, height: rh, scale: 1.0, focused: true };
            let mut resized = vec![MemSlot::new(rw, rh)];
            app.marker = DamageRect { x: 14, y: 9, width: 3, height: 3 };
            let _ = paint_slot(&mut app, &resized_info, &mut resized, 0, (rw, rh), abgr, false, now).unwrap();
            assert_eq!(resized[0].bytes, app.expected_frame(rw, rh, abgr));
            assert_eq!(app.full_draws, 3);
        }
    }

    #[test]
    fn partial_bgra_swap_only_swaps_painted_pixels_once() {
        let (w, h) = (8u32, 8u32);
        let info = SurfaceInfo { output: "DP-1".into(), width: w, height: h, scale: 1.0, focused: true };
        let mut app = MovingMarker {
            bg: [12, 34, 56, 255],
            marker: DamageRect { x: 2, y: 2, width: 2, height: 2 },
            prev_marker: None,
            fg: [200, 100, 50, 255],
            focus_only: false,
            full_draws: 0,
            partial_draws: 0,
        };
        let mut buffers = vec![MemSlot::new(w, h)];
        let now = Instant::now();
        // Frame 0: full paint in BGRA (`abgr = false`).
        paint_slot(&mut app, &info, &mut buffers, 0, (w, h), false, false, now).unwrap();
        // Plant a distinctive sentinel pixel at (0, 0) outside the next damage rect
        // to prove neither draw_region nor swap_rb_rect touches untouched pixels.
        buffers[0].bytes[0..4].copy_from_slice(&[99, 88, 77, 255]);
        app.marker = DamageRect { x: 4, y: 4, width: 2, height: 2 };
        let damage = paint_slot(&mut app, &info, &mut buffers, 0, (w, h), false, false, now).unwrap();
        assert_eq!(damage, DamageRect { x: 2, y: 2, width: 4, height: 4 });
        assert_eq!(&buffers[0].bytes[0..4], &[99, 88, 77, 255], "pixel outside paint_rect must stay untouched");
        // Pixel at (4, 4) was painted with RGBA [200, 100, 50, 255] and swapped once to BGRA [50, 100, 200, 255].
        let off = ((4 * w + 4) * BYTES_PER_PIXEL) as usize;
        assert_eq!(&buffers[0].bytes[off..off + 4], &[50, 100, 200, 255]);
    }

    #[test]
    fn surface_needs_redraw_skips_unfocused_output_when_app_opts_out() {
        let app = MovingMarker {
            bg: [0, 0, 0, 255],
            marker: DamageRect::EMPTY,
            prev_marker: None,
            fg: [255, 255, 255, 255],
            focus_only: true,
            full_draws: 0,
            partial_draws: 0,
        };
        let focused = SurfaceInfo { output: "eDP-1".into(), width: 1920, height: 1200, scale: 1.5, focused: true };
        let unfocused = SurfaceInfo { output: "DP-1".into(), width: 2560, height: 1440, scale: 1.5, focused: false };
        assert!(app.surface_needs_redraw(&focused));
        assert!(!app.surface_needs_redraw(&unfocused));
    }

    /// A surface that already took an integer buffer scale (e.g. from an early
    /// paint) must attach at scale 1 once fractional scale arrives — otherwise
    /// 2559×1599 under scale 2 is a protocol error.
    #[test]
    fn fractional_attach_scale_is_one_even_after_integer_preference() {
        const W: u32 = 1706;
        const H: u32 = 1066;
        const SCALE120: u32 = 180; // 1.5×
        assert!(uses_fractional_scale(true, SCALE120));
        assert_eq!(attach_buffer_scale(true, SCALE120, 2), 1);
        let (pw, ph, scale) = physical_size_of(W, H, true, SCALE120, 2);
        assert_eq!((pw, ph), (2559, 1599));
        assert!((scale - 1.5).abs() < 1e-6);
        assert_eq!(pw % attach_buffer_scale(true, SCALE120, 2) as u32, 0);
        assert_eq!(ph % attach_buffer_scale(true, SCALE120, 2) as u32, 0);
        // Without a preferred fractional scale yet, keep the integer factor.
        assert!(!uses_fractional_scale(true, 0));
        assert_eq!(attach_buffer_scale(true, 0, 2), 2);
        assert_eq!(physical_size_of(W, H, true, 0, 2), (W * 2, H * 2, 2.0));
    }

    #[test]
    fn aggregate_display_power_handles_multi_output_closed_lid_and_hotplug() {
        // Zero outputs (e.g. DisplayPort power-off hotplug) counts as off.
        assert!(aggregate_displays_off([]));
        // Connected outputs with no power protocol are treated as on.
        assert!(!aggregate_displays_off([None]));
        assert!(!aggregate_displays_off([None, None]));
        // Single output on vs off.
        assert!(!aggregate_displays_off([Some(true)]));
        assert!(aggregate_displays_off([Some(false)]));
        // Multi-monitor: off only when every reporting output is off
        // (keeps closed laptop lid + active external monitor as on).
        assert!(!aggregate_displays_off([Some(false), Some(true)]));
        assert!(aggregate_displays_off([Some(false), Some(false)]));
        // One output failed/unreported while the reporting output is off.
        assert!(aggregate_displays_off([None, Some(false)]));
    }

    #[test]
    fn a_failed_power_watcher_keeps_its_state_and_is_asked_for_again() {
        let start = Instant::now();
        for (was, other, off) in [(true, false, false), (true, true, false), (false, true, false), (false, false, true)] {
            let (mut failing, mut second) = (PowerWatch::default(), PowerWatch::default());
            failing.mode(was);
            second.mode(other);
            let displays_off = |a: &PowerWatch, b: &PowerWatch| aggregate_displays_off([a.on, b.on]);
            let before = displays_off(&failing, &second);
            failing.failed(start);
            assert_eq!(displays_off(&failing, &second), before);
            // The other display's next report is weighed with this one's.
            second.mode(other);
            assert_eq!(displays_off(&failing, &second), off);
            // Asked once per failure, when the wait is over.
            assert!(!failing.due(start));
            assert!(failing.due(start + POWER_RETRY) && !failing.due(start + POWER_RETRY));
            // It reports what happened in between.
            failing.mode(!was);
            assert_eq!(displays_off(&failing, &second), was && !other);
        }
        // Each failure in a row waits longer, up to the longest wait.
        let mut watch = PowerWatch::default();
        let mut last = Duration::ZERO;
        for _ in 0..40 {
            watch.failed(start);
            let wait = watch.retry.unwrap() - start;
            assert!(wait > last || wait == POWER_RETRY_MAX, "{wait:?}");
            last = wait;
        }
        assert_eq!(last, POWER_RETRY_MAX);
        watch.mode(true);
        watch.failed(start);
        assert_eq!(watch.retry, Some(start + POWER_RETRY));
    }

    #[test]
    fn displays_off_before_the_lock_are_reported_first() {
        assert!(power_at_lock(false).is_empty());
        // A display that wakes before the app was told is queued after it.
        let mut queued = power_at_lock(true);
        queued.push(DisplayPower::On);
        assert_eq!(queued, [DisplayPower::Off, DisplayPower::On]);
    }

    #[test]
    fn output_removal_never_transitions_displays_off_to_on() {
        // Removing a sleeping output while another output's power mode is
        // unknown (`None`, e.g. after `Failed` or awaiting initial `Mode`)
        // must keep `displays_off == true` so no spurious wake fires.
        assert!(next_displays_off_after_removal(true, [None]));
        assert!(next_displays_off_after_removal(true, [Some(true)]));
        // Removing the last output turns displays off.
        assert!(next_displays_off_after_removal(false, []));
        // Removing one on output while another stays on keeps displays on.
        assert!(!next_displays_off_after_removal(false, [Some(true)]));
    }

    #[test]
    fn unnamed_outputs_fall_back_to_unique_global_names() {
        assert_eq!(output_surface_name("DP-1", 42), "DP-1");
        assert_eq!(output_surface_name("", 7), "wl_output-7");
        assert_ne!(output_surface_name("", 7), output_surface_name("", 8));
    }

    #[test]
    fn triple_buffered_disjoint_damage_and_force_full_repair_all_siblings() {
        let (w, h) = (24u32, 16u32);
        let full = DamageRect::full(w, h);
        let info = SurfaceInfo { output: "DP-1".into(), width: w, height: h, scale: 1.0, focused: true };
        for abgr in [false, true] {
            let mut app = MovingMarker {
                bg: [16, 32, 64, 255],
                marker: DamageRect { x: 1, y: 1, width: 2, height: 2 },
                prev_marker: None,
                fg: [220, 60, 40, 255],
                focus_only: false,
                full_draws: 0,
                partial_draws: 0,
            };
            let mut buffers = (0..MAX_SHM_BUFFERS).map(|_| MemSlot::new(w, h)).collect::<Vec<_>>();
            let now = Instant::now();

            // Warm all 3 slots so each has a full initial frame.
            let warm_positions = [
                DamageRect { x: 1, y: 1, width: 2, height: 2 },
                DamageRect { x: 2, y: 1, width: 2, height: 2 },
                DamageRect { x: 3, y: 1, width: 2, height: 2 },
            ];
            for (slot, pos) in warm_positions.into_iter().enumerate() {
                app.marker = pos;
                let _ = paint_slot(&mut app, &info, &mut buffers, slot, (w, h), abgr, false, now).unwrap();
                assert_eq!(buffers[slot].bytes, app.expected_frame(w, h, abgr));
            }

            // Disjoint sequence: R1 on B0 -> R2 on B1 -> R3 on B2 -> reuse B0 repairing R2 ∪ R3.
            let r1 = DamageRect { x: 1, y: 10, width: 2, height: 2 };
            let r2 = DamageRect { x: 10, y: 2, width: 2, height: 2 };
            let r3 = DamageRect { x: 18, y: 12, width: 3, height: 2 };

            app.marker = r1;
            let d1 = paint_slot(&mut app, &info, &mut buffers, 0, (w, h), abgr, false, now).unwrap();
            assert_eq!(buffers[0].pending_repair, None);
            assert_eq!(buffers[0].bytes, app.expected_frame(w, h, abgr));

            app.marker = r2;
            let d2 = paint_slot(&mut app, &info, &mut buffers, 1, (w, h), abgr, false, now).unwrap();
            assert_eq!(buffers[1].pending_repair, None);
            assert_eq!(buffers[0].pending_repair, Some(d2));
            assert_eq!(buffers[1].bytes, app.expected_frame(w, h, abgr));

            app.marker = r3;
            let d3 = paint_slot(&mut app, &info, &mut buffers, 2, (w, h), abgr, false, now).unwrap();
            assert_eq!(buffers[2].pending_repair, None);
            assert_eq!(buffers[0].pending_repair, Some(d2.union(d3)));
            assert_eq!(buffers[1].pending_repair, Some(d3));
            assert_eq!(buffers[2].bytes, app.expected_frame(w, h, abgr));

            // Reusing B0 must repair R2 ∪ R3 and match the full reference frame byte-for-byte.
            app.marker = DamageRect { x: 12, y: 6, width: 2, height: 2 };
            let _ = paint_slot(&mut app, &info, &mut buffers, 0, (w, h), abgr, false, now).unwrap();
            assert_eq!(buffers[0].pending_repair, None);
            assert_eq!(buffers[0].bytes, app.expected_frame(w, h, abgr));
            let _ = d1;

            // force_full = true must record full pending_repair on every sibling buffer.
            let forced = paint_slot(&mut app, &info, &mut buffers, 1, (w, h), abgr, true, now).unwrap();
            assert_eq!(forced, full);
            assert_eq!(buffers[1].pending_repair, None);
            assert_eq!(buffers[0].pending_repair, Some(full));
            assert_eq!(buffers[2].pending_repair, Some(full));
        }
    }

    #[test]
    fn multi_output_deferred_frame_pending_redraw_survives_sibling_drawn() {
        struct MultiOutputApp {
            dirty: bool,
        }
        impl MultiOutputApp {
            fn surface_needs_redraw(&self) -> bool {
                self.dirty
            }
            fn drawn(&mut self) {
                self.dirty = false;
            }
        }
        struct MockSurface {
            dirty: bool,
            pending_app_redraw: bool,
            frame_pending: bool,
            has_free_buffer: bool,
            paints: Vec<bool>,
        }

        let mut app = MultiOutputApp { dirty: true };
        let mut out_a = MockSurface {
            dirty: false,
            pending_app_redraw: false,
            frame_pending: false,
            has_free_buffer: true,
            paints: Vec::new(),
        };
        let mut out_b = MockSurface {
            dirty: false,
            pending_app_redraw: false,
            frame_pending: true,
            has_free_buffer: true,
            paints: Vec::new(),
        };

        // Round 1: Output A paints immediately while Output B is waiting on its frame callback.
        let mut painted = false;
        for s in [&mut out_a, &mut out_b] {
            let app_wants = app.surface_needs_redraw();
            if let SurfacePaintPlan::Paint { force_full } =
                evaluate_surface_paint(s.dirty, &mut s.pending_app_redraw, s.frame_pending, app_wants, || s.has_free_buffer)
            {
                s.paints.push(force_full);
                s.frame_pending = true;
                s.dirty = false;
                s.pending_app_redraw = false;
                painted = true;
            }
        }
        assert!(painted);
        app.drawn();
        assert!(!app.dirty, "Output A's commit cleared app.dirty");
        assert_eq!(out_a.paints, vec![false]);
        assert!(out_b.paints.is_empty());
        assert!(out_b.pending_app_redraw, "Output B must latch pending_app_redraw while frame_pending");

        // Round 2: Output B's wl_callback.done arrives; even though app.dirty is now false,
        // Output B still repaints with force_full == false (preserving partial damage).
        out_b.frame_pending = false;
        let app_wants = app.surface_needs_redraw();
        assert!(!app_wants);
        let plan = evaluate_surface_paint(
            out_b.dirty,
            &mut out_b.pending_app_redraw,
            out_b.frame_pending,
            app_wants,
            || out_b.has_free_buffer,
        );
        assert_eq!(plan, SurfacePaintPlan::Paint { force_full: false });
        out_b.dirty = false;
        out_b.pending_app_redraw = false;

        // Round 3: No free buffer also latches pending_app_redraw until a buffer is released.
        app.dirty = true;
        out_b.frame_pending = false;
        out_b.has_free_buffer = false;
        assert_eq!(
            evaluate_surface_paint(out_b.dirty, &mut out_b.pending_app_redraw, out_b.frame_pending, app.surface_needs_redraw(), || out_b.has_free_buffer),
            SurfacePaintPlan::Skip
        );
        assert!(out_b.pending_app_redraw);
        app.drawn();
        out_b.has_free_buffer = true;
        assert_eq!(
            evaluate_surface_paint(out_b.dirty, &mut out_b.pending_app_redraw, out_b.frame_pending, app.surface_needs_redraw(), || out_b.has_free_buffer),
            SurfacePaintPlan::Paint { force_full: false }
        );
    }
}
