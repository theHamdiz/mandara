//! The CPU-rendered Mandara shell binary (Milestone 1 vertical slice).
//!
//! No GPU context is created: CPUI builds frames into an `Offscreen` target and
//! `LayerHost` copies them into a `wl_shm` layer surface. Frames are built only
//! when a backend message or input event arrives.

use anyhow::{Result, bail};
use cpui::{Context, FontSet, Offscreen, Theme};
use mandara_cpui::{
    app::{BarApp, LauncherApp, LauncherVisibility, OsdApp},
    audio::volume_change,
    fonts::font_set,
    ipc::{Command as IpcCommand, Server as IpcServer},
    surface::{LayerHost, Rect},
    text_input::{ImeTarget, TextInput, clear_ime_input, route_ime},
};
use std::time::{Duration, Instant};

/// Fallback output width until Milestone 2 reads output geometry.
const DEFAULT_WIDTH: u32 = 1920;
/// A compact logical size for the top-right volume OSD.
const OSD_WIDTH: u32 = 320;
const OSD_HEIGHT: u32 = 112;
/// Bounds config-change latency without scheduling animation frames. The
/// watcher itself coalesces a burst of editor writes over the same interval.
const CONFIG_POLL_INTERVAL: Duration = Duration::from_millis(150);
/// The requested cadence only while a CPUI spring has visible movement.
const ANIMATION_FRAME_INTERVAL: Duration = Duration::from_millis(16);

/// A transient OSD shares the bar's UI thread but owns its own Wayland
/// connection and CPUI offscreen target. That keeps the bar responsive while
/// the OSD releases all of its resources as soon as its hold expires.
struct ActiveOsd {
    host: LayerHost,
    target: Offscreen,
    context: Context,
    app: OsdApp,
    bootstrap_frames: u8,
}

struct ActiveLauncher {
    host: LayerHost,
    target: Offscreen,
    context: Context,
    app: LauncherApp,
    /// CPUI reported a focused text field on the last frame.
    ime_focused: bool,
}

impl ActiveLauncher {
    fn new(fonts: &FontSet) -> Result<Self> {
        let (width, height): (u32, u32) = (640, 420);
        let mut host = LayerHost::osd(width, height)?;
        host.set_input_region(&[Rect {
            x: 0,
            y: 0,
            width: i32::try_from(width)?,
            height: i32::try_from(height)?,
        }]);
        Ok(Self {
            host,
            target: Offscreen::with_fonts(width as f32, height as f32, 1.0, fonts)?,
            context: Context::new(Theme::dark()),
            app: LauncherApp::default(),
            ime_focused: false,
        })
    }

    /// Returns one selected launcher result for the shell coordinator.
    fn pump(&mut self) -> Result<Option<String>> {
        self.host.wait(Some(Duration::ZERO))?;
        let input = self.host.take_input();
        if input.pointer.is_some() || input.pressed || input.released {
            self.context.input.pointer = input.pointer;
            self.context.input.pressed = input.pressed;
            self.context.input.released = input.released;
        }
        let output = self.context.frame(&mut self.target, &mut self.app);
        self.ime_focused = output.ime;
        if output.drawn {
            self.host.present(&self.target.snapshot().pixels)?;
        }
        Ok(self.app.take_activation())
    }

    /// Only a focused query receives IME text while this layer is mapped.
    fn ime_target(&self) -> ImeTarget {
        ImeTarget::for_launcher(true, self.ime_focused && self.app.query_focused())
    }
}

impl ActiveOsd {
    fn new(app: OsdApp, fonts: &FontSet) -> Result<Self> {
        let mut host = LayerHost::osd(OSD_WIDTH, OSD_HEIGHT)?;
        host.set_input_region(&[]);
        Ok(Self {
            host,
            target: Offscreen::with_fonts(OSD_WIDTH as f32, OSD_HEIGHT as f32, 1.0, fonts)?,
            context: Context::new(Theme::dark()),
            app,
            bootstrap_frames: 2,
        })
    }

    fn volume(percent: f32, muted: bool, fonts: &FontSet) -> Result<Self> {
        Self::new(OsdApp::volume(percent, muted, Instant::now()), fonts)
    }

    fn brightness(percent: f32, fonts: &FontSet) -> Result<Self> {
        Self::new(OsdApp::brightness(percent, Instant::now()), fonts)
    }

    fn set_volume(&mut self, percent: f32, muted: bool) {
        self.app.set_volume(percent, muted, Instant::now());
    }

    fn set_brightness(&mut self, percent: f32) {
        self.app.set_brightness(percent, Instant::now());
    }

    /// Dispatches compositor releases and presents only initial or changed
    /// frames. `false` means the OSD can now be dropped.
    fn pump(&mut self) -> Result<bool> {
        self.host.wait(Some(Duration::ZERO))?;
        if self.bootstrap_frames != 0 || self.app.needs_redraw() {
            let frames = self.bootstrap_frames.max(1);
            for _ in 0..frames {
                let output = self.context.frame(&mut self.target, &mut self.app);
                if output.drawn {
                    self.host.present(&self.target.snapshot().pixels)?;
                }
                self.bootstrap_frames = self.bootstrap_frames.saturating_sub(1);
            }
            self.app.mark_presented();
        }
        Ok(self.app.visible_at(Instant::now()))
    }

    fn remaining(&self) -> Duration {
        self.app.remaining(Instant::now())
    }
}

fn show_volume_osd(
    osd: &mut Option<ActiveOsd>,
    percent: f32,
    muted: bool,
    fonts: &FontSet,
) -> Result<()> {
    match osd.as_mut() {
        Some(active) => active.set_volume(percent, muted),
        None => *osd = Some(ActiveOsd::volume(percent, muted, fonts)?),
    }
    Ok(())
}

fn show_brightness_osd(osd: &mut Option<ActiveOsd>, percent: f32, fonts: &FontSet) -> Result<()> {
    match osd.as_mut() {
        Some(active) => active.set_brightness(percent),
        None => *osd = Some(ActiveOsd::brightness(percent, fonts)?),
    }
    Ok(())
}

/// Turns a press/release pair received in one Wayland dispatch into the two
/// CPUI frames a button needs. Virtual pointer devices can disappear straight
/// after releasing, so their last surface position is kept for that release.
fn input_frame(
    mut input: mandara_cpui::surface::InputState,
    pending_release: &mut bool,
    last_pointer: &mut Option<(f32, f32)>,
) -> mandara_cpui::surface::InputState {
    if input.last_pointer.is_some() {
        *last_pointer = input.last_pointer;
    }
    if *pending_release {
        input.pointer = *last_pointer;
        input.released = true;
        *pending_release = false;
    } else if input.pressed && input.released {
        input.pointer = input.pointer.or(*last_pointer);
        input.released = false;
        *pending_release = true;
    } else if input.pointer.is_none() && (input.pressed || input.released) {
        input.pointer = *last_pointer;
    }
    input
}

fn main() -> Result<()> {
    let mut args = std::env::args().skip(1);
    match args.next().as_deref() {
        Some("--version") => {
            // `cargo xtask sandbox up` asks every shell binary for this compact
            // form before it writes the matching language pack into the demo home.
            println!("mandara {}", env!("CARGO_PKG_VERSION"));
            Ok(())
        }
        Some("--osd-volume") => {
            let percent = args
                .next()
                .ok_or_else(|| anyhow::anyhow!("--osd-volume needs a percentage"))?
                .parse::<f32>()
                .map_err(|_| anyhow::anyhow!("--osd-volume expects a number"))?;
            let muted = match args.next().as_deref() {
                None => false,
                Some("--muted") => true,
                Some(option) => bail!("unknown --osd-volume option: {option}"),
            };
            run_volume_osd(percent, muted)
        }
        Some("--launcher") => run_launcher(),
        // xtask invokes the shell binary with `run`; retain that established
        // contract while allowing direct execution with no arguments.
        Some("run") | None => run_bar(),
        Some(option) => bail!("unknown option: {option}"),
    }
}

/// Opens the first CPU-rendered launcher layer for standalone verification.
fn run_launcher() -> Result<()> {
    let width = 640;
    let height = 420;
    let mut host = LayerHost::osd(width, height)?;
    host.set_input_region(&[Rect {
        x: 0,
        y: 0,
        width: i32::try_from(width)?,
        height: i32::try_from(height)?,
    }]);
    let fonts = font_set();
    let mut target = Offscreen::with_fonts(width as f32, height as f32, 1.0, &fonts)?;
    let mut context = Context::new(Theme::dark());
    let mut app = LauncherApp::default();
    let mut ime = match TextInput::connect() {
        Ok(ime) => {
            let mut ime = ime;
            ime.enable();
            Some(ime)
        }
        Err(error) => {
            tracing::warn!("text-input-v3 unavailable; IME integration disabled: {error:#}");
            None
        }
    };
    let mut last_ime_rect = None;
    loop {
        host.wait(Some(CONFIG_POLL_INTERVAL))?;
        if let Some(ime) = ime.as_mut()
            && let Err(error) = ime.dispatch()
        {
            tracing::warn!("dispatching text-input-v3: {error:#}");
        }
        let input = host.take_input();
        if input.pointer.is_some() || input.pressed || input.released {
            context.input.pointer = input.pointer;
            context.input.pressed = input.pressed;
            context.input.released = input.released;
        }
        let output = context.frame(&mut target, &mut app);
        if output.drawn {
            host.present(&target.snapshot().pixels)?;
        }
        if let Some(ime) = ime.as_mut() {
            let committed = ime.take_commit();
            let composition = ime.composition().clone();
            route_ime(
                ImeTarget::for_launcher(true, output.ime && app.query_focused()),
                committed.as_deref(),
                &composition,
                None,
                Some(&mut context.input),
            );
            if let Some(rect) = app.query_rect()
                && Some(rect) != last_ime_rect
            {
                ime.set_cursor_rectangle(rect.x, rect.y, rect.width, rect.height);
                last_ime_rect = Some(rect);
            }
        }
        if let Some(selected) = app.take_activation() {
            if let Some(ime) = ime.as_mut() {
                ime.disable();
            }
            clear_ime_input(&mut context.input);
            tracing::info!(%selected, "launcher result selected; standalone launcher closing");
            return Ok(());
        }
    }
}

/// Shows one transient volume OSD, then releases its Wayland layer and shm
/// buffers. Service integration will reuse this model through the shell IPC;
/// the command makes the second-phase surface independently testable today.
fn run_volume_osd(percent: f32, muted: bool) -> Result<()> {
    let fonts = font_set();
    let mut osd = ActiveOsd::volume(percent, muted, &fonts)?;
    while osd.pump()? {
        osd.host.wait(Some(osd.remaining()))?;
    }
    Ok(())
}

fn run_bar() -> Result<()> {
    let mut store = mandara_config::ConfigStore::open_default()?;
    let mut watcher = store.watch(CONFIG_POLL_INTERVAL)?;
    let config_changes = watcher.receiver();
    let config = store.snapshot();
    mandara_i18n::set_language(config.general.locale.lang());
    let bar_height = config.bar.height.clamp(1.0, 256.0).round() as u32;
    let mut host = LayerHost::new(DEFAULT_WIDTH, bar_height)?;
    host.set_input_region(&[Rect {
        x: 0,
        y: 0,
        width: i32::try_from(DEFAULT_WIDTH)?,
        height: i32::try_from(bar_height)?,
    }]);
    let mut applied_input_regions = Vec::new();
    // Resolve stable system font paths. This avoids relying on CPUI's default
    // discovery in the sandbox's empty per-user font configuration.
    let fonts = font_set();
    let mut target = Offscreen::with_fonts(DEFAULT_WIDTH as f32, bar_height as f32, 1.0, &fonts)?;
    let mut target_dimensions = (DEFAULT_WIDTH, bar_height);
    let mut context = Context::new(Theme::dark());
    let mut app = BarApp::default();
    app.apply_plugin_config(&config);
    // CPUI owns the same user-only shell endpoint when it is the active
    // shell. Tests can opt out to avoid claiming a shared session socket.
    let ipc = match std::env::var_os("MANDARA_NO_IPC") {
        Some(_) => None,
        None => Some(IpcServer::bind(mandara_config::paths::ipc_socket())?),
    };
    let mut osd: Option<ActiveOsd> = None;
    let mut launcher: Option<ActiveLauncher> = None;
    let mut launcher_visibility = LauncherVisibility::default();
    // The actor owns PulseAudio/PipeWire I/O and emits only snapshots that
    // differ from its last read. CPUI consumes those snapshots without ever
    // blocking its Wayland/UI loop.
    let audio = mandara_services::spawn_audio_service();
    let mut previous_audio = None;
    // The sysfs watcher is absent on devices without a hardware backlight
    // (external monitors, desktop PCs); that is a normal no-op, not a shell
    // startup failure.
    let backlight = mandara_services::backlight::watch_backlight();
    // Text-input-v3 is optional on a layer-shell compositor. Keep the CPU bar
    // usable without it and enable Fcitx5 integration whenever it is offered.
    let mut ime = match TextInput::connect() {
        Ok(ime) => Some(ime),
        Err(error) => {
            tracing::warn!("text-input-v3 unavailable; IME integration disabled: {error:#}");
            None
        }
    };

    // The launcher query's caret box, in launcher-surface logical pixels. A
    // change moves the Fcitx5 candidate window without polling it each frame.
    let mut last_ime_rect: Option<Rect> = None;
    let (_tx, rx) = std::sync::mpsc::channel::<String>();
    // CPUI's first offscreen frame establishes retained paint state; its
    // documented offscreen flow presents once more before relying on dirty
    // events. Keep that second bootstrap frame without introducing a steady
    // render loop on an iGPU-only machine.
    let mut bootstrap_frames = 2_u8;
    let mut pending_release = false;
    let mut last_pointer = None;
    let mut last_frame = Instant::now();
    loop {
        // Wayland input wakes this immediately. The bounded wait also lets us
        // consume config-watcher events; it never schedules a frame itself.
        let mut wait = if pending_release {
            Duration::ZERO
        } else if app.is_animating() {
            ANIMATION_FRAME_INTERVAL
        } else {
            CONFIG_POLL_INTERVAL
        };
        if let Some(active) = osd.as_ref() {
            wait = wait.min(active.remaining());
        }
        host.wait(Some(wait))?;
        // Dispatch before the launcher is pumped so a commit queued while it
        // is mapped is routed with that frame's focus, not after it closes.
        if let Some(ime) = ime.as_mut()
            && let Err(error) = ime.dispatch()
        {
            tracing::warn!("dispatching text-input-v3: {error:#}");
        }
        if let Some(ipc) = ipc.as_ref() {
            for command in ipc.drain() {
                match command {
                    IpcCommand::ShowVolume { percent, muted } => {
                        show_volume_osd(&mut osd, f32::from(percent), muted, &fonts)?;
                    }
                    IpcCommand::ShowBrightness { percent } => {
                        show_brightness_osd(&mut osd, f32::from(percent), &fonts)?;
                    }
                }
            }
        }
        while let Ok(next) = audio.updates.try_recv() {
            if let Some(previous) = previous_audio.as_ref()
                && let Some(change) = volume_change(previous, &next)
            {
                show_volume_osd(&mut osd, change.percent, change.muted, &fonts)?;
            }
            previous_audio = Some(next);
        }
        if let Some(backlight) = backlight.as_ref() {
            while let Ok(next) = backlight.try_recv() {
                show_brightness_osd(&mut osd, next.level() * 100.0, &fonts)?;
            }
        }
        if let Some(active) = osd.as_mut()
            && !active.pump()?
        {
            osd = None;
        }
        if let Some(active) = launcher.as_mut()
            && let Some(selected) = active.pump()?
        {
            // The CPUI layer has completed the UI activation transition. The
            // application-command broker is deliberately not linked here yet,
            // so do not guess executable names from display labels.
            tracing::info!(%selected, "launcher result selected; closing launcher layer");
            launcher_visibility.close();
            launcher = None;
            if let Some(ime) = ime.as_mut() {
                ime.disable();
            }
            clear_ime_input(&mut context.input);
            last_ime_rect = None;
        }
        let dimensions = host.dimensions();
        if dimensions != target_dimensions {
            target = Offscreen::with_fonts(dimensions.0 as f32, dimensions.1 as f32, 1.0, &fonts)?;
            target_dimensions = dimensions;
            host.set_input_region(&[Rect {
                x: 0,
                y: 0,
                width: i32::try_from(dimensions.0)?,
                height: i32::try_from(dimensions.1)?,
            }]);
            applied_input_regions.clear();
            app.dirty = true;
        }
        let elapsed_s = last_frame.elapsed().as_secs_f32();
        last_frame = Instant::now();
        app.advance_animation(elapsed_s);
        while config_changes.try_recv().is_ok() {
            if let Err(error) = watcher.refresh() {
                tracing::warn!("watching config links: {error:#}");
            }
            match store.reload_from_disk() {
                Ok(mandara_config::ReloadOutcome::Changed) => {
                    mandara_i18n::set_language(store.get().general.locale.lang());
                    app.apply_plugin_config(store.get());
                }
                Ok(mandara_config::ReloadOutcome::Unchanged) => {}
                Err(error) => tracing::warn!("reloading config: {error:#}"),
            }
        }
        while let Ok(title) = rx.try_recv() {
            app.title = title;
            app.dirty = true;
        }
        let ime_focus = launcher
            .as_ref()
            .map_or(ImeTarget::Bar, ActiveLauncher::ime_target);
        if let Some(ime) = ime.as_mut() {
            let committed = ime.take_commit();
            let composition = ime.composition().clone();
            let launcher_input = launcher.as_mut().map(|active| &mut active.context.input);
            if route_ime(
                ime_focus,
                committed.as_deref(),
                &composition,
                Some(&mut context.input),
                launcher_input,
            ) && ime_focus == ImeTarget::Bar
            {
                app.dirty = true;
            }
            if let Some(rect) = launcher.as_ref().and_then(|active| active.app.query_rect())
                && Some(rect) != last_ime_rect
            {
                ime.set_cursor_rectangle(rect.x, rect.y, rect.width, rect.height);
                last_ime_rect = Some(rect);
            }
        }

        let pointer = input_frame(host.take_input(), &mut pending_release, &mut last_pointer);
        if pointer.pointer.is_some() || pointer.pressed || pointer.released || pointer.scroll != 0.0
        {
            context.input.pointer = pointer.pointer;
            context.input.pressed = pointer.pressed;
            context.input.released = pointer.released;
            context.input.scroll = pointer.scroll;
            app.dirty = true;
            // Fcitx5 candidate window follows the focused text field. While
            // the launcher is mapped its query rect is sent from the IME
            // routing above, so do not pull the candidate box back to the bar.
            if launcher.is_none()
                && let Some(ime) = ime.as_mut()
            {
                ime.set_cursor_rectangle(8, 8, 120, i32::try_from(bar_height)?);
            }
        }

        if bootstrap_frames != 0 || app.dirty {
            // Submit CPUI's two initial retained-mode passes together. Waiting
            // between them would make an immediate screenshot capture the
            // setup frame instead of the painted bar.
            // CPUI retains enough layout state that a button release can
            // produce a transient partial first frame. Submit its settled
            // follow-up immediately for any dirty bar update, rather than
            // leaving a one-poll-interval flash in the top bar.
            let frames = if bootstrap_frames != 0 {
                bootstrap_frames
            } else {
                2
            };
            for _ in 0..frames {
                let output = context.frame(&mut target, &mut app);
                if output.drawn {
                    let regions = app.input_regions();
                    if !regions.is_empty() && regions != applied_input_regions {
                        host.set_input_region(regions);
                        applied_input_regions = regions.to_vec();
                    }
                    host.present(&target.snapshot().pixels)?;
                }
                bootstrap_frames = bootstrap_frames.saturating_sub(1);
            }
            if app.take_active_plugin().as_deref() == Some("launcher") {
                // The same bar chip is the close affordance while the layer is
                // already mapped; avoid allocating a replacement surface.
                if !launcher_visibility.toggle() {
                    launcher = None;
                    if let Some(ime) = ime.as_mut() {
                        ime.disable();
                    }
                    clear_ime_input(&mut context.input);
                    last_ime_rect = None;
                } else {
                    launcher = Some(ActiveLauncher::new(&fonts)?);
                    if let Some(ime) = ime.as_mut() {
                        ime.enable();
                    }
                    // The query now owns IME: no bar commit or preedit may
                    // survive underneath the mapped launcher layer.
                    clear_ime_input(&mut context.input);
                    last_ime_rect = None;
                }
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_batched_click_becomes_press_then_release() {
        let mut pending_release = false;
        let mut last_pointer = None;
        let press = input_frame(
            mandara_cpui::surface::InputState {
                last_pointer: Some((8.0, 12.0)),
                pressed: true,
                released: true,
                ..Default::default()
            },
            &mut pending_release,
            &mut last_pointer,
        );
        assert!(press.pressed);
        assert!(!press.released);
        assert_eq!(press.pointer, Some((8.0, 12.0)));
        assert!(pending_release);

        let release = input_frame(
            mandara_cpui::surface::InputState::default(),
            &mut pending_release,
            &mut last_pointer,
        );
        assert!(!release.pressed);
        assert!(release.released);
        assert_eq!(release.pointer, Some((8.0, 12.0)));
        assert!(!pending_release);
    }
}
