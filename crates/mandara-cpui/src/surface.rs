//! One `zwlr_layer_surface_v1` bar surface backed by CPUI's offscreen pixels.
//!
//! `mandara_core::shm_canvas::Host` is deliberately not used here: it hard-codes
//! all-sided anchors, `exclusive_zone = -1` and keyboard `None`, which cannot
//! express the shell bar. The buffer pattern (memfd → mmap → `wl_shm_pool`) is
//! the same one that crate uses for the software wallpaper.

use std::fs::File;
use std::os::fd::AsFd as _;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::Duration;

use anyhow::{Context as _, Result};
use wayland_client::globals::{GlobalListContents, registry_queue_init};
use wayland_client::protocol::{
    wl_buffer, wl_compositor, wl_output, wl_pointer, wl_region, wl_registry, wl_seat, wl_shm,
    wl_shm_pool, wl_surface,
};
use wayland_client::{Connection, Dispatch, EventQueue, QueueHandle, WEnum};
use wayland_protocols_wlr::layer_shell::v1::client::{zwlr_layer_shell_v1, zwlr_layer_surface_v1};

/// Number of shm buffers in flight: one attached, one being painted.
const BUFFERS: usize = 2;
/// Bytes per pixel of the shm format CPUI snapshots use.
const BYTES_PER_PIXEL: u32 = 4;
/// Stable layer-shell namespace shared with the current shell, kept locally so
/// the CPU host does not pull GPUI in through `mandara-core`.
const BAR_NAMESPACE: &str = "mandara-bar";
/// Layer-shell namespace for transient CPU-rendered on-screen displays.
const OSD_NAMESPACE: &str = "mandara-osd";

/// A rectangle in surface-local logical pixels, used for input regions.
#[derive(Copy, Clone, Debug, PartialEq, Eq)]
pub struct Rect {
    pub x: i32,
    pub y: i32,
    pub width: i32,
    pub height: i32,
}

/// Pointer state collected since the last frame, ready for `cpui::Input`.
#[derive(Copy, Clone, Debug, Default, PartialEq)]
pub struct InputState {
    pub pointer: Option<(f32, f32)>,
    /// Most recent position, retained across a pointer leave so a short-lived
    /// virtual pointer can still deliver its final button release.
    pub last_pointer: Option<(f32, f32)>,
    pub pressed: bool,
    pub released: bool,
    pub scroll: f32,
}

struct Buffer {
    buffer: wl_buffer::WlBuffer,
    busy: Arc<AtomicBool>,
    map: memmap2::MmapMut,
    _file: File,
}

impl Drop for Buffer {
    fn drop(&mut self) {
        self.buffer.destroy();
    }
}

fn new_buffer(
    shm: &wl_shm::WlShm,
    qh: &QueueHandle<State>,
    width: u32,
    height: u32,
) -> Result<Buffer> {
    let stride = width
        .checked_mul(BYTES_PER_PIXEL)
        .context("stride overflow")?;
    let size = u64::from(stride) * u64::from(height);
    let len = i32::try_from(size).context("wl_shm buffer too large")?;
    let fd = rustix::fs::memfd_create("mandara-cpui", rustix::fs::MemfdFlags::CLOEXEC)
        .context("memfd_create")?;
    rustix::fs::ftruncate(&fd, size).context("ftruncate")?;
    let file = File::from(fd);
    // SAFETY: the memfd is private to this process and the compositor only
    // reads it; it is never shrunk or written through another mapping.
    let map = unsafe { memmap2::MmapMut::map_mut(&file) }.context("mmap")?;
    let pool = shm.create_pool(file.as_fd(), len, qh, ());
    let busy = Arc::new(AtomicBool::new(false));
    let buffer = pool.create_buffer(
        0,
        i32::try_from(width)?,
        i32::try_from(height)?,
        i32::try_from(stride)?,
        wl_shm::Format::Argb8888,
        qh,
        busy.clone(),
    );
    pool.destroy();
    Ok(Buffer {
        buffer,
        busy,
        map,
        _file: file,
    })
}

struct State {
    compositor: wl_compositor::WlCompositor,
    shm: wl_shm::WlShm,
    layer_shell: zwlr_layer_shell_v1::ZwlrLayerShellV1,
    layer: Option<zwlr_layer_surface_v1::ZwlrLayerSurfaceV1>,
    width: u32,
    height: u32,
    configured: bool,
    pointer_position: Option<(f32, f32)>,
    pointer_changed: bool,
    last_pointer: Option<(f32, f32)>,
    /// Created only after the seat advertises pointer capability. A headless
    /// compositor gets that capability when the virtual test pointer appears.
    pointer_device: Option<wl_pointer::WlPointer>,
    pressed: bool,
    released: bool,
    scroll: f32,
}

/// Layer-shell uses zero in a configure event for a client-chosen axis.
fn configured_dimension(current: u32, configured: u32) -> u32 {
    if configured == 0 { current } else { configured }
}

impl Dispatch<wl_registry::WlRegistry, GlobalListContents> for State {
    fn event(
        _state: &mut Self,
        _: &wl_registry::WlRegistry,
        _: wl_registry::Event,
        _: &GlobalListContents,
        _: &Connection,
        _: &QueueHandle<Self>,
    ) {
    }
}

impl Dispatch<wl_compositor::WlCompositor, ()> for State {
    fn event(
        _state: &mut Self,
        _: &wl_compositor::WlCompositor,
        _: wl_compositor::Event,
        _: &(),
        _: &Connection,
        _: &QueueHandle<Self>,
    ) {
    }
}

impl Dispatch<wl_shm::WlShm, ()> for State {
    fn event(
        _state: &mut Self,
        _: &wl_shm::WlShm,
        _: wl_shm::Event,
        _: &(),
        _: &Connection,
        _: &QueueHandle<Self>,
    ) {
    }
}

impl Dispatch<wl_shm_pool::WlShmPool, ()> for State {
    fn event(
        _state: &mut Self,
        _: &wl_shm_pool::WlShmPool,
        _: wl_shm_pool::Event,
        _: &(),
        _: &Connection,
        _: &QueueHandle<Self>,
    ) {
    }
}

impl Dispatch<zwlr_layer_shell_v1::ZwlrLayerShellV1, ()> for State {
    fn event(
        _state: &mut Self,
        _: &zwlr_layer_shell_v1::ZwlrLayerShellV1,
        _: zwlr_layer_shell_v1::Event,
        _: &(),
        _: &Connection,
        _: &QueueHandle<Self>,
    ) {
    }
}

impl Dispatch<wl_output::WlOutput, ()> for State {
    fn event(
        _state: &mut Self,
        _: &wl_output::WlOutput,
        _: wl_output::Event,
        _: &(),
        _: &Connection,
        _: &QueueHandle<Self>,
    ) {
    }
}

impl Dispatch<wl_surface::WlSurface, ()> for State {
    fn event(
        _state: &mut Self,
        _: &wl_surface::WlSurface,
        _: wl_surface::Event,
        _: &(),
        _: &Connection,
        _: &QueueHandle<Self>,
    ) {
    }
}

impl Dispatch<wl_region::WlRegion, ()> for State {
    fn event(
        _state: &mut Self,
        _: &wl_region::WlRegion,
        _: wl_region::Event,
        _: &(),
        _: &Connection,
        _: &QueueHandle<Self>,
    ) {
    }
}

impl Dispatch<wl_seat::WlSeat, ()> for State {
    fn event(
        state: &mut Self,
        seat: &wl_seat::WlSeat,
        event: wl_seat::Event,
        _: &(),
        _: &Connection,
        qh: &QueueHandle<Self>,
    ) {
        if let wl_seat::Event::Capabilities {
            capabilities: WEnum::Value(capabilities),
        } = event
        {
            if capabilities.contains(wl_seat::Capability::Pointer) {
                if state.pointer_device.is_none() {
                    state.pointer_device = Some(seat.get_pointer(qh, ()));
                }
            } else if let Some(pointer) = state.pointer_device.take() {
                pointer.release();
                state.pointer_position = None;
            }
        }
    }
}

impl Dispatch<wl_pointer::WlPointer, ()> for State {
    fn event(
        state: &mut Self,
        _: &wl_pointer::WlPointer,
        event: wl_pointer::Event,
        _: &(),
        _: &Connection,
        _: &QueueHandle<Self>,
    ) {
        match event {
            wl_pointer::Event::Enter {
                surface_x,
                surface_y,
                ..
            }
            | wl_pointer::Event::Motion {
                surface_x,
                surface_y,
                ..
            } => {
                state.pointer_position = Some((surface_x as f32, surface_y as f32));
                state.last_pointer = state.pointer_position;
                state.pointer_changed = true;
            }
            wl_pointer::Event::Leave { .. } => {
                state.pointer_position = None;
                state.pointer_changed = true;
            }
            wl_pointer::Event::Button {
                state: button_state,
                ..
            } => match button_state {
                WEnum::Value(wl_pointer::ButtonState::Pressed) => state.pressed = true,
                WEnum::Value(wl_pointer::ButtonState::Released) => state.released = true,
                _ => {}
            },
            wl_pointer::Event::Axis {
                axis: WEnum::Value(wl_pointer::Axis::VerticalScroll),
                value,
                ..
            } => state.scroll += value as f32,
            _ => {}
        }
    }
}

impl Dispatch<wl_buffer::WlBuffer, Arc<AtomicBool>> for State {
    fn event(
        _state: &mut Self,
        _: &wl_buffer::WlBuffer,
        event: wl_buffer::Event,
        busy: &Arc<AtomicBool>,
        _: &Connection,
        _: &QueueHandle<Self>,
    ) {
        if let wl_buffer::Event::Release = event {
            busy.store(false, Ordering::Release);
        }
    }
}

impl Dispatch<zwlr_layer_surface_v1::ZwlrLayerSurfaceV1, ()> for State {
    fn event(
        state: &mut Self,
        layer: &zwlr_layer_surface_v1::ZwlrLayerSurfaceV1,
        event: zwlr_layer_surface_v1::Event,
        _: &(),
        _: &Connection,
        _: &QueueHandle<Self>,
    ) {
        match event {
            zwlr_layer_surface_v1::Event::Configure {
                serial,
                width,
                height,
            } => {
                layer.ack_configure(serial);
                // A zero dimension means that the compositor leaves that
                // axis client-decided; keep the requested bar dimension so
                // no zero-sized shm buffer can be allocated.
                state.width = configured_dimension(state.width, width);
                state.height = configured_dimension(state.height, height);
                state.configured = true;
            }
            zwlr_layer_surface_v1::Event::Closed => state.configured = false,
            _ => {}
        }
    }
}

/// The bar surface and its presentation buffers.
pub struct LayerHost {
    conn: Connection,
    queue: EventQueue<State>,
    state: State,
    surface: wl_surface::WlSurface,
    buffers: Vec<Buffer>,
}

impl LayerHost {
    /// Connects, binds the layer shell and creates a top-anchored bar surface.
    pub fn new(logical_width: u32, logical_height: u32) -> Result<Self> {
        Self::connect(logical_width, logical_height, LayerKind::Bar)
    }

    /// Connects a non-exclusive, top-right transient OSD surface. It has no
    /// input region and is dropped after its hold timeout, so an idle shell
    /// owns no extra layer surface or shm buffers.
    pub fn osd(logical_width: u32, logical_height: u32) -> Result<Self> {
        Self::connect(logical_width, logical_height, LayerKind::Osd)
    }

    fn connect(logical_width: u32, logical_height: u32, kind: LayerKind) -> Result<Self> {
        anyhow::ensure!(
            logical_width != 0 && logical_height != 0,
            "layer dimensions must be non-zero"
        );
        let conn = Connection::connect_to_env().context("connecting to Wayland")?;
        let (globals, queue) = registry_queue_init::<State>(&conn).context("Wayland globals")?;
        let qh = queue.handle();
        let compositor: wl_compositor::WlCompositor =
            globals.bind(&qh, 4..=6, ()).context("wl_compositor")?;
        let shm: wl_shm::WlShm = globals.bind(&qh, 1..=1, ()).context("wl_shm")?;
        let layer_shell: zwlr_layer_shell_v1::ZwlrLayerShellV1 = globals
            .bind(&qh, 1..=4, ())
            .context("zwlr_layer_shell_v1")?;
        let output = globals
            .contents()
            .with_list(|list| {
                list.iter().find(|g| g.interface == "wl_output").map(|g| {
                    globals.registry().bind::<wl_output::WlOutput, _, _>(
                        g.name,
                        g.version.min(4),
                        &qh,
                        (),
                    )
                })
            })
            .context("no wl_output")?;

        let mut state = State {
            compositor,
            shm,
            layer_shell,
            layer: None,
            width: logical_width,
            height: logical_height,
            configured: false,
            pointer_position: None,
            pointer_changed: false,
            last_pointer: None,
            pointer_device: None,
            pressed: false,
            released: false,
            scroll: 0.0,
        };
        let seat = globals
            .contents()
            .with_list(|list| {
                list.iter().find(|g| g.interface == "wl_seat").map(|g| {
                    globals.registry().bind::<wl_seat::WlSeat, _, _>(
                        g.name,
                        g.version.min(7),
                        &qh,
                        (),
                    )
                })
            })
            .context("no wl_seat")?;
        let _ = seat;
        let surface = state.compositor.create_surface(&qh, ());
        let layer = state.layer_shell.get_layer_surface(
            &surface,
            Some(&output),
            zwlr_layer_shell_v1::Layer::Top,
            kind.namespace().to_string(),
            &qh,
            (),
        );
        layer.set_anchor(kind.anchor());
        layer.set_size(state.width, state.height);
        layer.set_margin(kind.margin_top(), kind.margin_right(), 0, 0);
        layer.set_exclusive_zone(kind.exclusive_zone(state.height)?);
        layer.set_keyboard_interactivity(kind.keyboard_interactivity());
        surface.commit();
        state.layer = Some(layer);
        let mut queue = queue;
        queue
            .roundtrip(&mut state)
            .context("layer surface roundtrip")?;

        let mut buffers = Vec::with_capacity(BUFFERS);
        for _ in 0..BUFFERS {
            buffers.push(new_buffer(&state.shm, &qh, state.width, state.height)?);
        }
        Ok(Self {
            conn,
            queue,
            state,
            surface,
            buffers,
        })
    }

    /// Current configured dimensions in logical pixels.
    pub fn dimensions(&self) -> (u32, u32) {
        (self.state.width, self.state.height)
    }

    fn recreate_buffers_if_needed(&mut self) -> Result<()> {
        let width = self.state.width;
        let height = self.state.height;
        let expected_len =
            usize::try_from(u64::from(width) * u64::from(height) * u64::from(BYTES_PER_PIXEL))?;
        if self
            .buffers
            .first()
            .is_some_and(|buffer| buffer.map.len() == expected_len)
        {
            return Ok(());
        }
        // The layer configure applies before the next frame. Dropping old
        // `wl_buffer` objects is legal after attachment; the compositor keeps
        // its own reference until it sends `release`.
        self.buffers.clear();
        let qh = self.queue.handle();
        for _ in 0..BUFFERS {
            self.buffers
                .push(new_buffer(&self.state.shm, &qh, width, height)?);
        }
        Ok(())
    }

    /// Draws CPUI's `0xAARRGGBB` pixels into a free shm buffer and commits.
    /// Returns `false` when every buffer is still held by the compositor.
    pub fn present(&mut self, pixels: &[u32]) -> Result<bool> {
        self.recreate_buffers_if_needed()?;
        let height = self.state.height as usize;
        let width = self.state.width as usize;
        anyhow::ensure!(
            pixels.len() == width * height,
            "CPUI snapshot size does not match the shm buffer"
        );
        let Some(buf) = self
            .buffers
            .iter_mut()
            .find(|b| !b.busy.load(Ordering::Acquire))
        else {
            return Ok(false);
        };
        // AARRGGBB in memory on little-endian is B,G,R,A — `wl_shm` Argb8888.
        let bytes = std::mem::size_of_val(pixels);
        // SAFETY: u32 is plain old data; this byte slice is read-only and does
        // not outlive `pixels`, which outlives the copy.
        let raw = unsafe { std::slice::from_raw_parts(pixels.as_ptr().cast::<u8>(), bytes) };
        buf.map[..bytes].copy_from_slice(raw);
        buf.busy.store(true, Ordering::Release);
        self.surface.attach(Some(&buf.buffer), 0, 0);
        self.surface
            .damage_buffer(0, 0, i32::try_from(width)?, i32::try_from(height)?);
        self.surface.commit();
        self.conn.flush().context("Wayland flush")?;
        Ok(true)
    }

    /// Takes pointer input accumulated since the previous frame.
    pub fn take_input(&mut self) -> InputState {
        InputState {
            pointer: std::mem::take(&mut self.state.pointer_changed)
                .then_some(self.state.pointer_position)
                .flatten(),
            last_pointer: self.state.last_pointer,
            pressed: std::mem::take(&mut self.state.pressed),
            released: std::mem::take(&mut self.state.released),
            scroll: std::mem::take(&mut self.state.scroll),
        }
    }

    /// Replaces the surface's input region with `rects` (empty = no input).
    pub fn set_input_region(&mut self, rects: &[Rect]) {
        let qh = self.queue.handle();
        let region = self.state.compositor.create_region(&qh, ());
        for rect in rects {
            region.add(rect.x, rect.y, rect.width, rect.height);
        }
        self.surface.set_input_region(Some(&region));
        region.destroy();
    }

    /// Dispatches pending events, flushes, and waits up to `timeout` for more.
    pub fn wait(&mut self, timeout: Option<Duration>) -> Result<()> {
        self.queue
            .dispatch_pending(&mut self.state)
            .context("Wayland dispatch")?;
        self.conn.flush().context("Wayland flush")?;
        let Some(guard) = self.queue.prepare_read() else {
            return Ok(());
        };
        let fd = guard.connection_fd();
        let mut fds = [rustix::event::PollFd::new(
            &fd,
            rustix::event::PollFlags::IN,
        )];
        let ts = timeout.map(|t| rustix::event::Timespec {
            tv_sec: i64::try_from(t.as_secs()).unwrap_or(i64::MAX),
            tv_nsec: t.subsec_nanos() as i64,
        });
        match rustix::event::poll(&mut fds, ts.as_ref()) {
            Ok(_) | Err(rustix::io::Errno::INTR) => {}
            Err(err) => return Err(err).context("poll"),
        }
        if !fds[0].revents().is_empty() {
            if let Err(err) = guard.read()
                && !matches!(err, wayland_client::backend::WaylandError::Io(ref e) if e.kind() == std::io::ErrorKind::WouldBlock)
            {
                return Err(err).context("reading Wayland events");
            }
        } else {
            drop(guard);
        }
        self.queue
            .dispatch_pending(&mut self.state)
            .context("Wayland dispatch")?;
        Ok(())
    }
}

/// The small set of layer-shell policies the CPU presenter needs today. The
/// policy remains separate from CPUI so future toasts and notifications can
/// share the safe wl_shm lifecycle without inheriting bar reservations.
#[derive(Copy, Clone, Debug, PartialEq, Eq)]
enum LayerKind {
    Bar,
    Osd,
}

impl LayerKind {
    fn namespace(self) -> &'static str {
        match self {
            Self::Bar => BAR_NAMESPACE,
            Self::Osd => OSD_NAMESPACE,
        }
    }

    fn anchor(self) -> zwlr_layer_surface_v1::Anchor {
        match self {
            Self::Bar => {
                zwlr_layer_surface_v1::Anchor::Top
                    | zwlr_layer_surface_v1::Anchor::Left
                    | zwlr_layer_surface_v1::Anchor::Right
            }
            Self::Osd => zwlr_layer_surface_v1::Anchor::Top | zwlr_layer_surface_v1::Anchor::Right,
        }
    }

    fn margin_top(self) -> i32 {
        match self {
            Self::Bar => 0,
            Self::Osd => 24,
        }
    }

    fn margin_right(self) -> i32 {
        match self {
            Self::Bar => 0,
            Self::Osd => 24,
        }
    }

    fn exclusive_zone(self, height: u32) -> Result<i32> {
        match self {
            Self::Bar => i32::try_from(height).context("bar height exceeds layer-shell limit"),
            Self::Osd => Ok(0),
        }
    }

    fn keyboard_interactivity(self) -> zwlr_layer_surface_v1::KeyboardInteractivity {
        match self {
            Self::Bar => zwlr_layer_surface_v1::KeyboardInteractivity::OnDemand,
            Self::Osd => zwlr_layer_surface_v1::KeyboardInteractivity::None,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn zero_configure_dimensions_keep_the_requested_size() {
        assert_eq!(configured_dimension(1920, 0), 1920);
        assert_eq!(configured_dimension(32, 40), 40);
    }

    #[test]
    fn osd_layer_does_not_reserve_or_accept_keyboard_focus() {
        assert_eq!(LayerKind::Osd.namespace(), OSD_NAMESPACE);
        assert_eq!(LayerKind::Osd.exclusive_zone(112).unwrap(), 0);
        assert_eq!(
            LayerKind::Osd.keyboard_interactivity(),
            zwlr_layer_surface_v1::KeyboardInteractivity::None
        );
    }
}
