//! Native screen capture over `zwlr_screencopy_manager_v1` (pure Rust, no
//! external tools). Frames are copied into a memfd-backed `wl_shm` buffer
//! and read back through the file descriptor.

use std::os::fd::AsFd;

use anyhow::{Context as _, Result, anyhow, bail};
use wayland_client::globals::{GlobalListContents, registry_queue_init};
use wayland_client::protocol::{wl_buffer, wl_output, wl_registry, wl_shm, wl_shm_pool};
use wayland_client::{Connection, Dispatch, Proxy, QueueHandle, WEnum};
use wayland_protocols::xdg::xdg_output::zv1::client::{zxdg_output_manager_v1, zxdg_output_v1};
use wayland_protocols_wlr::output_power_management::v1::client::{zwlr_output_power_manager_v1, zwlr_output_power_v1};
use wayland_protocols_wlr::screencopy::v1::client::{zwlr_screencopy_frame_v1, zwlr_screencopy_manager_v1};

fn fallback_result(result: Result<Vec<Capture>>) -> Result<Vec<Capture>> {
    result.context(mandara_i18n::t("This compositor has no wlr-screencopy, and KWin's ScreenShot2 could not be used"))
}

mod kwin;
mod composite;
pub mod panel;
pub use composite::composite;
pub use mandara_av1::Orientation;

/// One captured output, upright as the person sees it.
#[derive(Clone, Debug)]
pub struct Capture {
    pub output: String,
    /// Logical geometry of the output in the compositor layout.
    pub logical: (i32, i32, i32, i32),
    /// Physical pixel size of `rgba`.
    pub width: u32,
    pub height: u32,
    /// Tightly packed RGBA8.
    pub rgba: Vec<u8>,
}

/// Bytes per RGBA pixel.
pub(crate) const RGBA_BYTES: usize = 4;

/// How a supported `wl_shm` format lays one pixel out in memory. The formats
/// follow DRM fourcc naming, which describes a little-endian packed word, so
/// the bytes in memory run in the reverse order of the name.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct PixelLayout {
    /// Bytes per pixel: 4 for the 32-bit formats, 3 for the packed 24-bit ones.
    pub bytes: u8,
    /// Memory order is B,G,R (`true`) or R,G,B (`false`).
    pub bgr: bool,
    /// The fourth byte is alpha rather than padding.
    pub alpha: bool,
}

impl PixelLayout {
    /// B,G,R,x in memory (`Xrgb8888`).
    pub const BGRX: Self = Self { bytes: 4, bgr: true, alpha: false };
    /// R,G,B,x in memory (`Xbgr8888`).
    pub const RGBX: Self = Self { bytes: 4, bgr: false, alpha: false };
    /// Packed R,G,B in memory (`Bgr888`).
    pub const RGB: Self = Self { bytes: 3, bgr: false, alpha: false };

    /// The layout of a format captures can read, or `None` when unsupported.
    pub const fn of(format: wl_shm::Format) -> Option<Self> {
        Some(match format {
            // [31:0] A:R:G:B / x:R:G:B little-endian: B,G,R,A in memory.
            wl_shm::Format::Argb8888 => Self { alpha: true, ..Self::BGRX },
            wl_shm::Format::Xrgb8888 => Self::BGRX,
            // [31:0] A:B:G:R / x:B:G:R little-endian: R,G,B,A in memory.
            wl_shm::Format::Abgr8888 => Self { alpha: true, ..Self::RGBX },
            wl_shm::Format::Xbgr8888 => Self::RGBX,
            // [23:0] R:G:B little-endian: B,G,R in memory.
            wl_shm::Format::Rgb888 => Self { bgr: true, ..Self::RGB },
            // [23:0] B:G:R little-endian: R,G,B in memory.
            wl_shm::Format::Bgr888 => Self::RGB,
            _ => return None,
        })
    }

    /// Formats are preferred by this rank: 32-bit frames convert in place.
    const fn rank(self) -> u8 {
        self.bytes
    }

    /// Expands one row of these pixels into straight RGBA8.
    fn expand_row(self, src: &[u8], dst: &mut [u8]) {
        if self.bytes == 4 { self.expand::<4>(src, dst) } else { self.expand::<3>(src, dst) }
    }

    #[inline(always)]
    fn expand<const N: usize>(self, src: &[u8], dst: &mut [u8]) {
        let (r, b) = if self.bgr { (2, 0) } else { (0, 2) };
        let alpha = self.alpha && N == RGBA_BYTES;
        for (px, d) in src.as_chunks::<N>().0.iter().zip(dst.as_chunks_mut::<RGBA_BYTES>().0) {
            *d = [px[r], px[1], px[b], if alpha { px[N - 1] } else { u8::MAX }];
        }
    }
}

/// The shared-memory buffer the compositor asked for, in a supported format.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct ShmOffer {
    format: wl_shm::Format,
    layout: PixelLayout,
    width: u32,
    height: u32,
    stride: u32,
}

impl ShmOffer {
    /// Bytes of the shm buffer, after checking the stride holds a row of
    /// this format's pixels and the pool size fits the protocol's `i32`.
    fn size(&self) -> Result<usize> {
        let (width, height, stride) = (u64::from(self.width), u64::from(self.height), u64::from(self.stride));
        let size = stride * height;
        anyhow::ensure!(
            width > 0 && height > 0 && stride >= width * u64::from(self.layout.bytes) && size <= i32::MAX as u64,
            "invalid capture dimensions: {}x{} with stride {} for {:?}",
            self.width,
            self.height,
            self.stride,
            self.format
        );
        Ok(size as usize)
    }

    /// Bytes of the tightly packed RGBA frame made from this buffer.
    fn rgba_len(&self) -> usize {
        (self.width as usize).saturating_mul(self.height as usize).saturating_mul(RGBA_BYTES)
    }
}

impl Capture {
    /// Physical pixels per logical pixel.
    pub fn scale(&self) -> f32 {
        if self.logical.2 > 0 { self.width as f32 / self.logical.2 as f32 } else { 1.0 }
    }

    /// Crops a logical-space rect (relative to this output) into an image.
    pub fn crop_logical(&self, x: f32, y: f32, w: f32, h: f32) -> image::RgbaImage {
        let s = self.scale();
        let x0 = ((x * s).round().max(0.0) as u32).min(self.width);
        let y0 = ((y * s).round().max(0.0) as u32).min(self.height);
        let x1 = (((x + w) * s).round().max(0.0) as u32).clamp(x0, self.width);
        let y1 = (((y + h) * s).round().max(0.0) as u32).clamp(y0, self.height);
        // A borrowed view: only the cropped pixels are copied (the whole
        // frame used to be cloned first — 33 MB at 4K).
        let (w, h) = ((x1 - x0).max(1), (y1 - y0).max(1));
        let mut out = image::RgbaImage::new(w, h);
        let (stride, row) = (self.width as usize * RGBA_BYTES, w as usize * RGBA_BYTES);
        for (dy, dst) in out.chunks_exact_mut(row).enumerate() {
            let start = (y0 as usize + dy) * stride + x0 as usize * RGBA_BYTES;
            if let Some(src) = self.rgba.get(start..start + row) {
                dst.copy_from_slice(src);
            }
        }
        out
    }

    /// The whole frame, without another copy of it.
    pub fn into_image(self) -> image::RgbaImage {
        let (width, height) = (self.width, self.height);
        image::RgbaImage::from_raw(width, height, self.rgba).unwrap_or_else(|| image::RgbaImage::new(width, height))
    }

    pub fn to_image(&self) -> image::RgbaImage {
        image::RgbaImage::from_raw(self.width, self.height, self.rgba.clone()).unwrap_or_else(|| image::RgbaImage::new(self.width, self.height))
    }
}

#[derive(Default)]
struct OutputInfo {
    name: String,
    logical: (i32, i32, i32, i32),
    /// How the output's own frames lie, for a rotated or mirrored monitor.
    orientation: Orientation,
}

/// How a frame of an output with this transform lies in its buffer.
fn orientation_of(transform: wl_output::Transform) -> Orientation {
    use wl_output::Transform;
    let (swap, flip_x, flip_y) = match transform {
        Transform::_90 => (true, false, true),
        Transform::_180 => (false, true, true),
        Transform::_270 => (true, true, false),
        Transform::Flipped => (false, true, false),
        Transform::Flipped90 => (true, false, false),
        Transform::Flipped180 => (false, false, true),
        Transform::Flipped270 => (true, true, true),
        _ => (false, false, false),
    };
    Orientation { swap, flip_x, flip_y }
}

#[derive(Default)]
struct FrameState {
    /// The best supported shm buffer offered so far.
    buffer: Option<ShmOffer>,
    /// The first shm format offered that captures can't read, for the error.
    rejected: Option<WEnum<wl_shm::Format>>,
    buffer_done: bool,
    /// How the finished frame lies (`None` until it is ready).
    finished: Option<Orientation>,
    failed: bool,
    y_invert: bool,
    /// The output it shows, by index in [`State::outputs`].
    output: usize,
}

impl FrameState {
    /// The frame's pixels are complete. They keep the way their output lies
    /// now: it can turn before they are read.
    fn finish(&mut self, output: Orientation) {
        self.finished = Some(self.orientation(output));
    }

    /// How this frame lies: its output's way, with the buffer's rows
    /// upside down on top where the compositor says so.
    fn orientation(&self, output: Orientation) -> Orientation {
        Orientation { flip_y: output.flip_y != self.y_invert, ..output }
    }

    /// Keeps the best supported offer: a 32-bit format beats a 24-bit one
    /// whatever order they arrive in, the first of equal rank stays, and an
    /// unsupported format never replaces a supported one.
    fn offer(&mut self, format: WEnum<wl_shm::Format>, width: u32, height: u32, stride: u32) {
        let supported = match format {
            WEnum::Value(format) => PixelLayout::of(format).map(|layout| ShmOffer { format, layout, width, height, stride }),
            WEnum::Unknown(_) => None,
        };
        match supported {
            Some(offer) if self.buffer.is_none_or(|kept| offer.layout.rank() > kept.layout.rank()) => self.buffer = Some(offer),
            Some(_) => {}
            None => {
                self.rejected.get_or_insert(format);
            }
        }
    }

    /// Every buffer offer has arrived: v3 ends them with `buffer_done`,
    /// older versions send exactly one.
    fn negotiated(&self, v3: bool) -> bool {
        if v3 { self.buffer_done } else { self.buffer.is_some() || self.rejected.is_some() }
    }

    /// The chosen buffer, or an error naming what the compositor offered.
    fn chosen(&self) -> Result<ShmOffer> {
        match (self.buffer, self.rejected) {
            (Some(offer), _) => Ok(offer),
            (None, Some(WEnum::Value(format))) => bail!("unsupported screencopy shm format {format:?}"),
            (None, Some(WEnum::Unknown(raw))) => bail!("unsupported screencopy shm format 0x{raw:08x}"),
            (None, None) => bail!("the compositor offered no shared-memory capture buffer"),
        }
    }
}

#[derive(Default)]
struct State {
    outputs: Vec<(wl_output::WlOutput, OutputInfo)>,
    frame: FrameState,
    /// Power mode reported for each output, by index in `outputs`: `Some(false)`
    /// when the output is switched off (DPMS), `None` until it is reported.
    power: Vec<Option<bool>>,
}

impl Dispatch<wl_registry::WlRegistry, GlobalListContents> for State {
    fn event(_: &mut Self, _: &wl_registry::WlRegistry, _: wl_registry::Event, _: &GlobalListContents, _: &Connection, _: &QueueHandle<Self>) {}
}
impl Dispatch<wl_output::WlOutput, usize> for State {
    fn event(state: &mut Self, _: &wl_output::WlOutput, event: wl_output::Event, idx: &usize, _: &Connection, _: &QueueHandle<Self>) {
        if let wl_output::Event::Geometry { transform: WEnum::Value(transform), .. } = event
            && let Some((_, info)) = state.outputs.get_mut(*idx)
        {
            info.orientation = orientation_of(transform);
        }
    }
}
impl Dispatch<wl_shm::WlShm, ()> for State {
    fn event(_: &mut Self, _: &wl_shm::WlShm, _: wl_shm::Event, _: &(), _: &Connection, _: &QueueHandle<Self>) {}
}
impl Dispatch<wl_shm_pool::WlShmPool, ()> for State {
    fn event(_: &mut Self, _: &wl_shm_pool::WlShmPool, _: wl_shm_pool::Event, _: &(), _: &Connection, _: &QueueHandle<Self>) {}
}
impl Dispatch<wl_buffer::WlBuffer, ()> for State {
    fn event(_: &mut Self, _: &wl_buffer::WlBuffer, _: wl_buffer::Event, _: &(), _: &Connection, _: &QueueHandle<Self>) {}
}
impl Dispatch<zxdg_output_manager_v1::ZxdgOutputManagerV1, ()> for State {
    fn event(_: &mut Self, _: &zxdg_output_manager_v1::ZxdgOutputManagerV1, _: zxdg_output_manager_v1::Event, _: &(), _: &Connection, _: &QueueHandle<Self>) {}
}
impl Dispatch<zxdg_output_v1::ZxdgOutputV1, usize> for State {
    fn event(state: &mut Self, _: &zxdg_output_v1::ZxdgOutputV1, event: zxdg_output_v1::Event, idx: &usize, _: &Connection, _: &QueueHandle<Self>) {
        let Some((_, info)) = state.outputs.get_mut(*idx) else { return };
        match event {
            zxdg_output_v1::Event::Name { name } => info.name = name,
            zxdg_output_v1::Event::LogicalPosition { x, y } => {
                info.logical.0 = x;
                info.logical.1 = y;
            }
            zxdg_output_v1::Event::LogicalSize { width, height } => {
                info.logical.2 = width;
                info.logical.3 = height;
            }
            _ => {}
        }
    }
}
impl Dispatch<zwlr_output_power_manager_v1::ZwlrOutputPowerManagerV1, ()> for State {
    fn event(_: &mut Self, _: &zwlr_output_power_manager_v1::ZwlrOutputPowerManagerV1, _: zwlr_output_power_manager_v1::Event, _: &(), _: &Connection, _: &QueueHandle<Self>) {}
}
impl Dispatch<zwlr_output_power_v1::ZwlrOutputPowerV1, usize> for State {
    fn event(state: &mut Self, _: &zwlr_output_power_v1::ZwlrOutputPowerV1, event: zwlr_output_power_v1::Event, idx: &usize, _: &Connection, _: &QueueHandle<Self>) {
        let Some(mode) = state.power.get_mut(*idx) else { return };
        match event {
            zwlr_output_power_v1::Event::Mode { mode: WEnum::Value(reported) } => *mode = Some(reported != zwlr_output_power_v1::Mode::Off),
            // An output whose power can't be read is captured as before.
            zwlr_output_power_v1::Event::Failed => *mode = Some(true),
            _ => {}
        }
    }
}
impl Dispatch<zwlr_screencopy_manager_v1::ZwlrScreencopyManagerV1, ()> for State {
    fn event(_: &mut Self, _: &zwlr_screencopy_manager_v1::ZwlrScreencopyManagerV1, _: zwlr_screencopy_manager_v1::Event, _: &(), _: &Connection, _: &QueueHandle<Self>) {}
}
impl Dispatch<zwlr_screencopy_frame_v1::ZwlrScreencopyFrameV1, ()> for State {
    fn event(state: &mut Self, _: &zwlr_screencopy_frame_v1::ZwlrScreencopyFrameV1, event: zwlr_screencopy_frame_v1::Event, _: &(), _: &Connection, _: &QueueHandle<Self>) {
        use zwlr_screencopy_frame_v1::Event;
        match event {
            Event::Buffer { format, width, height, stride } => state.frame.offer(format, width, height, stride),
            Event::BufferDone => state.frame.buffer_done = true,
            Event::Flags { flags: WEnum::Value(f) } => state.frame.y_invert = f.contains(zwlr_screencopy_frame_v1::Flags::YInvert),
            Event::Ready { .. } => {
                let output = state.outputs.get(state.frame.output).map(|(_, info)| info.orientation).unwrap_or_default();
                state.frame.finish(output);
            }
            Event::Failed => state.frame.failed = true,
            _ => {}
        }
    }
}

/// Converts a shm buffer in any format [`PixelLayout::of`] accepts to
/// tightly packed RGBA.
pub fn to_rgba(format: wl_shm::Format, width: u32, height: u32, stride: u32, data: &[u8], y_invert: bool) -> Result<Vec<u8>> {
    let layout = PixelLayout::of(format).with_context(|| format!("unsupported shm format {format:?}"))?;
    let (h, stride) = (height as usize, stride as usize);
    let row = (width as usize).checked_mul(RGBA_BYTES).context("capture row overflow")?;
    // Cannot overflow: a pixel is never wider than its RGBA expansion.
    let src_row = width as usize * usize::from(layout.bytes);
    anyhow::ensure!(stride >= src_row, "capture stride {stride} is shorter than {width} {format:?} pixels");
    if data.len() < stride.checked_mul(h).context("capture size overflow")? {
        bail!("short buffer");
    }
    let mut out = vec![0u8; row.checked_mul(h).context("capture size overflow")?];
    if row == 0 {
        return Ok(out);
    }
    for (y, dst) in out.chunks_exact_mut(row).enumerate() {
        let start = (if y_invert { h - 1 - y } else { y }) * stride;
        layout.expand_row(&data[start..start + src_row], dst);
    }
    Ok(out)
}

/// Whether an output is known to be switched off. An output that hasn't
/// reported its power mode is treated as on.
fn output_is_off(mode: Option<bool>) -> bool {
    mode == Some(false)
}

/// Captures every output (cursor excluded).
pub fn capture_all() -> Result<Vec<Capture>> {
    capture_all_with(false)
}

/// Captures every output, with the pointer painted in when `cursor`.
pub fn capture_all_with(cursor: bool) -> Result<Vec<Capture>> {
    let mut captures = Vec::new();
    capture_with(cursor, None, |capture| captures.push(capture))?;
    Ok(captures)
}

/// Captures one output, with the pointer painted in when `cursor`.
pub fn capture_output(output: &str, cursor: bool) -> Result<Capture> {
    let mut capture = None;
    capture_with(cursor, Some((output, None)), |image| capture = Some(image))?;
    capture.context("capture output is off or no longer connected")
}

/// Capture only the panel's output-local rectangle, without allocating other outputs.
pub fn capture_region(output: &str, rect: (i32, i32, i32, i32)) -> Result<Capture> {
    anyhow::ensure!(!output.is_empty() && rect.2 > 0 && rect.3 > 0, "invalid panel capture target");
    let mut capture = None;
    capture_with(false, Some((output, Some(rect))), |image| capture = Some(image))?;
    capture.context("capture output is no longer connected")
}

/// Deliver owned frames sequentially: every output, one of them, or (for a
/// panel) a rectangle of one.
fn capture_with(cursor: bool, only: Option<(&str, Option<(i32, i32, i32, i32)>)>, mut receive: impl FnMut(Capture)) -> Result<()> {
    let output = only.map(|(name, _)| name);
    let target = only.and_then(|(name, rect)| Some((name, rect?)));
    let conn = Connection::connect_to_env().context("connecting to Wayland")?;
    let (globals, mut queue) = registry_queue_init::<State>(&conn)?;
    let qh = queue.handle();
    let mut state = State::default();
    let shm: wl_shm::WlShm = globals.bind(&qh, 1..=1, ()).context("wl_shm")?;
    let manager: Option<zwlr_screencopy_manager_v1::ZwlrScreencopyManagerV1> = globals.bind(&qh, 1..=3, ()).ok();
    let xdg: Option<zxdg_output_manager_v1::ZxdgOutputManagerV1> = globals.bind(&qh, 1..=3, ()).ok();
    let output_globals: Vec<_> = globals
        .contents()
        .with_list(|list| list.iter().filter(|g| g.interface == wl_output::WlOutput::interface().name).cloned().collect());
    for g in output_globals {
        let idx = state.outputs.len();
        let output: wl_output::WlOutput = globals.registry().bind(g.name, g.version.min(4), &qh, idx);
        if let Some(xdg) = &xdg {
            xdg.get_xdg_output(&output, &qh, idx);
        }
        state.outputs.push((output, OutputInfo::default()));
    }
    queue.roundtrip(&mut state)?;

    // A full capture reads which outputs are switched off, without changing
    // them. A compositor doesn't send a frame for an output that is off, so
    // asking for one would wait until it is switched on again.
    let power_objects = if target.is_none() {
        let power: Option<zwlr_output_power_manager_v1::ZwlrOutputPowerManagerV1> = globals.bind(&qh, 1..=1, ()).ok();
        state.power = vec![None; state.outputs.len()];
        let objects: Vec<_> = power
            .as_ref()
            .map(|power| state.outputs.iter().enumerate().map(|(i, (output, _))| power.get_output_power(output, &qh, i)).collect())
            .unwrap_or_default();
        if !objects.is_empty() {
            queue.roundtrip(&mut state)?;
        }
        objects
    } else {
        Vec::new()
    };
    let powered_off: Vec<bool> = (0..state.outputs.len()).map(|i| target.is_none() && output_is_off(state.power.get(i).copied().flatten())).collect();
    for object in power_objects {
        object.destroy();
    }

    let Some(manager) = manager else {
        if let Some((name, rect)) = target {
            let info = state.outputs.iter().find(|(_, info)| info.name == name).map(|(_, info)| info).context("capture output is no longer connected")?;
            receive(kwin::capture_area(info, rect)?);
        } else {
            let outputs: Vec<_> = state.outputs.iter().enumerate().filter(|(i, (_, info))| !powered_off[*i] && output.is_none_or(|name| info.name == name)).map(|(_, (_, info))| info).collect();
            for capture in fallback_result(kwin::capture(&outputs, cursor))? { receive(capture); }
        }
        return Ok(());
    };

    for i in 0..state.outputs.len() {
        if output.is_some_and(|name| state.outputs[i].1.name != name) { continue; }
        if powered_off[i] { continue; }
        state.frame = FrameState { output: i, ..FrameState::default() };
        let output = state.outputs[i].0.clone();
        let frame = match target {
            Some((_, (x, y, w, h))) => manager.capture_output_region(0, &output, x, y, w, h, &qh, ()),
            None => manager.capture_output(i32::from(cursor), &output, &qh, ()),
        };
        let v3 = manager.version() >= 3;
        while !state.frame.negotiated(v3) {
            if state.frame.failed {
                bail!("screencopy failed");
            }
            queue.blocking_dispatch(&mut state)?;
        }
        let offer = state.frame.chosen()?;
        let size = offer.size()?;
        if target.is_some() { anyhow::ensure!(size.max(offer.rgba_len()) <= panel::MAX_RAW_BYTES, "panel image exceeds the capture limit"); }
        let fd = rustix::fs::memfd_create("mandara-screencopy", rustix::fs::MemfdFlags::CLOEXEC)?;
        rustix::fs::ftruncate(&fd, size as u64)?;
        let pool = shm.create_pool(fd.as_fd(), size as i32, &qh, ());
        let buffer = pool.create_buffer(0, offer.width as i32, offer.height as i32, offer.stride as i32, offer.format, &qh, ());
        frame.copy(&buffer);
        let orientation = loop {
            if let Some(orientation) = state.frame.finished { break orientation; }
            if state.frame.failed {
                bail!("screencopy copy failed");
            }
            queue.blocking_dispatch(&mut state)?;
        };
        let info = &state.outputs[i].1;
        let rgba = read_upright(&std::fs::File::from(fd), offer, orientation, FRAME_PART)?;
        let (width, height) = orientation.size(offer.width, offer.height);
        let logical = match target {
            Some((_, (x, y, w, h))) => (info.logical.0.checked_add(x).context("capture origin overflow")?, info.logical.1.checked_add(y).context("capture origin overflow")?, w, h),
            None => info.logical,
        };
        receive(Capture { output: info.name.clone(), logical, width, height, rgba });
        buffer.destroy();
        pool.destroy();
        frame.destroy();
    }
    Ok(())
}

/// A finished frame as upright RGBA, read out of its shared buffer without
/// ever keeping it twice. A frame that lies another way is turned `part`
/// bytes at a time, straight into its place.
fn read_upright(shared: &std::fs::File, offer: ShmOffer, orientation: Orientation, part: usize) -> Result<Vec<u8>> {
    let ShmOffer { format, layout, width, height, stride } = offer;
    let size = offer.size()?;
    if !orientation.swap && !orientation.flip_x {
        // Room for the RGBA result too, so a 24-bit frame grows in place
        // (zeroed pages past the frame cost nothing until written).
        let mut data = vec![0; size.max(offer.rgba_len())];
        take_frame(shared, &mut data[..size])?;
        return to_rgba_owned(format, width, height, stride, data, orientation.flip_y);
    }
    let (w, h, stride) = (width as usize, height as usize, stride as usize);
    let (src_row, row) = (w * usize::from(layout.bytes), w * RGBA_BYTES);
    let upright_w = orientation.size(width, height).0 as usize;
    let rows = (part / stride).clamp(1, h);
    let (mut raw, mut strip) = (vec![0; rows * stride], vec![0; rows * row]);
    let mut out = vec![0; offer.rgba_len()];
    for top in (0..h).step_by(rows) {
        let count = rows.min(h - top);
        let raw = &mut raw[..count * stride];
        std::os::unix::fs::FileExt::read_exact_at(shared, raw, (top * stride) as u64)?;
        give_back(shared, (top * stride) as u64, raw.len() as u64);
        for (src, dst) in raw.chunks_exact(stride).zip(strip.chunks_exact_mut(row)) {
            layout.expand_row(&src[..src_row], dst);
        }
        let strip = strip[..count * row].as_chunks::<RGBA_BYTES>().0;
        let pixels = out.as_chunks_mut::<RGBA_BYTES>().0;
        let flipped = |at: usize, len: usize, flip: bool| if flip { len - 1 - at } else { at };
        if orientation.swap {
            // The strip's rows are neighbouring columns of the picture.
            for x in 0..w {
                let line = flipped(x, w, orientation.flip_x) * upright_w;
                for y in 0..count {
                    pixels[line + flipped(top + y, h, orientation.flip_y)] = strip[y * w + x];
                }
            }
        } else {
            for (y, line) in strip.chunks_exact(w).enumerate() {
                let start = flipped(top + y, h, orientation.flip_y) * w;
                for (to, from) in pixels[start..start + w].iter_mut().rev().zip(line) {
                    *to = *from;
                }
            }
        }
    }
    Ok(out)
}

/// Moves a finished frame out of its shared buffer, which gives each part
/// back as soon as it is read: the frame is never there twice.
fn take_frame(shared: &std::fs::File, frame: &mut [u8]) -> Result<()> {
    let mut at = 0;
    for part in frame.chunks_mut(FRAME_PART) {
        std::os::unix::fs::FileExt::read_exact_at(shared, part, at)?;
        give_back(shared, at, part.len() as u64);
        at += part.len() as u64;
    }
    Ok(())
}

/// Frees a part of a shared buffer that has been read. It only saves
/// memory: where that can't be done, the part goes with the buffer.
#[cfg(target_os = "linux")]
fn give_back(shared: &std::fs::File, at: u64, len: u64) {
    use rustix::fs::{FallocateFlags, fallocate};
    let _ = fallocate(shared, FallocateFlags::PUNCH_HOLE | FallocateFlags::KEEP_SIZE, at, len);
}

#[cfg(not(target_os = "linux"))]
fn give_back(_: &std::fs::File, _: u64, _: u64) {}

/// Bytes [`take_frame`] moves at a time.
const FRAME_PART: usize = 1 << 20;

/// Compact row padding and convert channels in the owned capture allocation.
/// `data` holds the frame in its first `stride × height` bytes; anything
/// after is spare room. 32-bit frames convert in place. 24-bit frames grow
/// in place too, into that room when the caller left enough for the RGBA
/// result (else the allocation grows once): no second frame-sized buffer.
pub(crate) fn to_rgba_owned(format: wl_shm::Format, width: u32, height: u32, stride: u32, mut data: Vec<u8>, y_invert: bool) -> Result<Vec<u8>> {
    let layout = PixelLayout::of(format).with_context(|| format!("unsupported capture format {format:?}"))?;
    let (rows, pitch) = (height as usize, stride as usize);
    let row = (width as usize).checked_mul(RGBA_BYTES).context("capture row overflow")?;
    let length = pitch.checked_mul(rows).context("capture size overflow")?;
    let src_row = width as usize * usize::from(layout.bytes);
    anyhow::ensure!(row > 0 && rows > 0 && pitch >= src_row && data.len() >= length, "invalid capture buffer");
    if src_row != row && pitch > row {
        // Row padding wider than a row's growth (only tiny frames): the
        // expansion could overtake rows not read yet, so copy.
        return to_rgba(format, width, height, stride, &data[..length], y_invert);
    }
    let (height, stride) = (rows, pitch);
    if y_invert {
        for y in 0..height / 2 {
            let (top, bottom) = data.split_at_mut((height - 1 - y) * stride);
            top[y * stride..(y + 1) * stride].swap_with_slice(&mut bottom[..stride]);
        }
    }
    if src_row != row {
        expand_in_place(layout, &mut data, width as usize, height, stride);
        return Ok(data);
    }
    for y in 0..height { data.copy_within(y * stride..y * stride + row, y * row); }
    data.truncate(row * height);
    let (bgr, opaque) = (layout.bgr, !layout.alpha);
    for pixel in data.as_chunks_mut::<RGBA_BYTES>().0 {
        if bgr { pixel.swap(0, 2); }
        if opaque { pixel[3] = u8::MAX; }
    }
    Ok(data)
}

/// Grows packed 24-bit rows (`stride` apart) into tightly packed RGBA in
/// `data` itself, resized to the RGBA length. It runs from the last pixel
/// to the first: a pixel's RGBA place never starts before its own bytes
/// (a row grows by at least its padding, a pixel by one byte), so nothing
/// is overwritten before it is read. Rows whose RGBA place starts past
/// their source (all but the first few) expand as whole rows.
fn expand_in_place(layout: PixelLayout, data: &mut Vec<u8>, width: usize, height: usize, stride: usize) {
    let (src_row, row) = (width * usize::from(layout.bytes), width * RGBA_BYTES);
    let length = row * height;
    if data.len() < length {
        data.reserve_exact(length - data.len());
    }
    data.resize(length, 0);
    let (r, b) = if layout.bgr { (2, 0) } else { (0, 2) };
    for y in (0..height).rev() {
        let (from, to) = (y * stride, y * row);
        if to >= from + src_row {
            let (source, target) = data.split_at_mut(to);
            layout.expand_row(&source[from..from + src_row], &mut target[..row]);
            continue;
        }
        for x in (0..width).rev() {
            let s = from + x * 3;
            let px = [data[s], data[s + 1], data[s + 2]];
            data[to + x * RGBA_BYTES..][..RGBA_BYTES].copy_from_slice(&[px[r], px[1], px[b], u8::MAX]);
        }
    }
}

/// One frame borrowed from a [`FrameSource`], as it lies in its buffer.
pub struct RawFrame<'a> {
    pub data: &'a [u8],
    pub width: u32,
    pub height: u32,
    pub stride: u32,
    /// Bytes per pixel (3 or 4) and channel order of `data`.
    pub layout: PixelLayout,
    pub orientation: Orientation,
}

impl RawFrame<'_> {
    /// The upright picture's size.
    pub fn size(&self) -> (u32, u32) {
        self.orientation.size(self.width, self.height)
    }
}

/// A persistent capture session on one output (optionally a region of
/// it) for recording: one connection and one shm buffer, reused per frame.
pub struct FrameSource {
    queue: wayland_client::EventQueue<State>,
    qh: QueueHandle<State>,
    state: State,
    shm: wl_shm::WlShm,
    manager: zwlr_screencopy_manager_v1::ZwlrScreencopyManagerV1,
    /// The output's index in `state.outputs`.
    output: usize,
    region: Option<(i32, i32, i32, i32)>,
    cursor: bool,
    buffer: Option<ShmBuffer>,
    data: Vec<u8>,
}

/// A shared-memory buffer: its pool, the buffer, the backing file and the
/// offer it was made for (format, pixel layout, width, height, stride).
type ShmBuffer = (wl_shm_pool::WlShmPool, wl_buffer::WlBuffer, std::fs::File, ShmOffer);

impl FrameSource {
    /// `output`: xdg-output name (empty = first output). `region`: logical
    /// `x, y, w, h` relative to that output.
    pub fn new(output: &str, region: Option<(i32, i32, i32, i32)>) -> Result<Self> {
        let conn = Connection::connect_to_env().context("connecting to Wayland")?;
        let (globals, mut queue) = registry_queue_init::<State>(&conn)?;
        let qh = queue.handle();
        let mut state = State::default();
        let shm: wl_shm::WlShm = globals.bind(&qh, 1..=1, ()).context("wl_shm")?;
        let manager: zwlr_screencopy_manager_v1::ZwlrScreencopyManagerV1 =
            globals.bind(&qh, 1..=3, ()).map_err(|_| anyhow!("compositor lacks zwlr_screencopy_manager_v1"))?;
        let xdg: Option<zxdg_output_manager_v1::ZxdgOutputManagerV1> = globals.bind(&qh, 1..=3, ()).ok();
        let output_globals: Vec<_> = globals
            .contents()
            .with_list(|list| list.iter().filter(|g| g.interface == wl_output::WlOutput::interface().name).cloned().collect());
        for g in output_globals {
            let idx = state.outputs.len();
            let o: wl_output::WlOutput = globals.registry().bind(g.name, g.version.min(4), &qh, idx);
            if let Some(xdg) = &xdg {
                xdg.get_xdg_output(&o, &qh, idx);
            }
            state.outputs.push((o, OutputInfo::default()));
        }
        queue.roundtrip(&mut state)?;
        let output = state
            .outputs
            .iter()
            .position(|(_, i)| output.is_empty() || i.name == output)
            .or((!state.outputs.is_empty()).then_some(0))
            .ok_or_else(|| anyhow!("no outputs"))?;
        Ok(Self { queue, qh, state, shm, manager, output, region, cursor: false, buffer: None, data: Vec::new() })
    }

    /// Include the pointer in captured frames (recordings).
    pub fn with_cursor(mut self, on: bool) -> Self {
        self.cursor = on;
        self
    }

    /// Captures the next frame (blocking until the compositor delivers it).
    pub fn next_frame(&mut self) -> Result<RawFrame<'_>> {
        self.state.frame = FrameState { output: self.output, ..FrameState::default() };
        let output = &self.state.outputs[self.output].0;
        let frame = match self.region {
            Some((x, y, w, h)) => self.manager.capture_output_region(self.cursor as i32, output, x, y, w.max(1), h.max(1), &self.qh, ()),
            None => self.manager.capture_output(self.cursor as i32, output, &self.qh, ()),
        };
        let v3 = self.manager.version() >= 3;
        while !self.state.frame.negotiated(v3) {
            if self.state.frame.failed {
                frame.destroy();
                bail!("screencopy failed");
            }
            self.queue.blocking_dispatch(&mut self.state)?;
        }
        let (offer, size) = match self.state.frame.chosen().and_then(|offer| Ok((offer, offer.size()?))) {
            Ok(chosen) => chosen,
            Err(error) => {
                frame.destroy();
                return Err(error);
            }
        };
        if self.buffer.as_ref().is_none_or(|b| b.3 != offer) {
            if let Some((pool, buffer, _, _)) = self.buffer.take() {
                buffer.destroy();
                pool.destroy();
            }
            let ShmOffer { format, width, height, stride, .. } = offer;
            let fd = rustix::fs::memfd_create("mandara-record", rustix::fs::MemfdFlags::CLOEXEC)?;
            rustix::fs::ftruncate(&fd, size as u64)?;
            let pool = self.shm.create_pool(fd.as_fd(), size as i32, &self.qh, ());
            let buffer = pool.create_buffer(0, width as i32, height as i32, stride as i32, format, &self.qh, ());
            self.buffer = Some((pool, buffer, std::fs::File::from(fd), offer));
            self.data = vec![0; size];
        }
        let Some((_, buffer, file, ShmOffer { layout, width, height, stride, .. })) = self.buffer.as_ref() else { bail!("no buffer") };
        frame.copy(buffer);
        let orientation = loop {
            if let Some(orientation) = self.state.frame.finished { break orientation; }
            if self.state.frame.failed {
                frame.destroy();
                bail!("screencopy copy failed");
            }
            self.queue.blocking_dispatch(&mut self.state)?;
        };
        frame.destroy();
        std::os::unix::fs::FileExt::read_exact_at(file, &mut self.data, 0)?;
        Ok(RawFrame { data: &self.data, width: *width, height: *height, stride: *stride, layout: *layout, orientation })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Issue #428: only an output that reported itself switched off is left
    /// out of a full capture.
    #[test]
    fn only_outputs_reported_off_are_skipped() {
        assert!(output_is_off(Some(false)));
        assert!(!output_is_off(Some(true)));
        assert!(!output_is_off(None), "an output that hasn't reported its power mode is captured");
    }

    /// A frame keeps the way it was drawn when its output turns before the
    /// pixels are read, and one that isn't ready has none.
    #[test]
    fn a_finished_frame_keeps_its_orientation() {
        use wl_output::Transform;
        for y_invert in [false, true] {
            let mut output = orientation_of(Transform::Normal);
            let mut frame = FrameState { y_invert, ..FrameState::default() };
            assert!(frame.finished.is_none());
            frame.finish(output);
            output = orientation_of(Transform::_180);
            let drawn = Orientation { flip_y: y_invert, ..orientation_of(Transform::Normal) };
            assert_eq!(frame.finished, Some(drawn));
            assert_ne!(frame.finished, Some(frame.orientation(output)));
        }
    }

    #[test]
    fn owned_capture_conversion_matches_the_oracle_without_reallocating() {
        for format in [wl_shm::Format::Argb8888, wl_shm::Format::Xrgb8888, wl_shm::Format::Abgr8888, wl_shm::Format::Xbgr8888] {
            for invert in [false, true] {
                let data: Vec<_> = (0..36).map(|i| (i * 7) as u8).collect();
                let expected = to_rgba(format, 2, 3, 12, &data, invert).unwrap();
                let pointer = data.as_ptr();
                let result = to_rgba_owned(format, 2, 3, 12, data, invert).unwrap();
                assert_eq!(result.as_ptr(), pointer);
                assert_eq!(result, expected);
            }
        }
        assert!(to_rgba_owned(wl_shm::Format::Argb8888, 2, 3, 7, vec![0; 21], false).is_err());
        assert!(to_rgba_owned(wl_shm::Format::Argb8888, 2, 3, 12, vec![0; 35], false).is_err());
    }

    /// A 3×2 frame of packed 24-bit pixels with two padding bytes per row,
    /// as the compositor lays it out: pixel `i` is `(10i, 10i + 1, 10i + 2)`
    /// in R,G,B order, written in the format's memory order.
    fn packed_24(format: wl_shm::Format) -> (Vec<u8>, Vec<u8>) {
        let (width, height, stride) = (3, 2, 11);
        let mut data = vec![0xEE; stride * height];
        let mut upright = Vec::new();
        for y in 0..height {
            for x in 0..width {
                let i = (y * width + x) as u8;
                let (r, g, b) = (10 * i, 10 * i + 1, 10 * i + 2);
                let memory = if format == wl_shm::Format::Rgb888 { [b, g, r] } else { [r, g, b] };
                data[y * stride + x * 3..][..3].copy_from_slice(&memory);
                upright.extend([r, g, b, u8::MAX]);
            }
        }
        (data, upright)
    }

    /// A 24-bit frame given room for its RGBA result grows in that same
    /// allocation: the shm copy and the RGBA image are never both alive.
    #[test]
    fn packed_24_bit_frames_grow_in_the_capture_allocation() {
        for format in [wl_shm::Format::Bgr888, wl_shm::Format::Rgb888] {
            for (width, height, padding) in [(64usize, 9usize, 0usize), (37, 6, 1), (5, 4, 3), (1, 3, 1), (2, 2, 2), (2, 2, 4)] {
                let stride = width * 3 + padding;
                let frame: Vec<u8> = (0..stride * height).map(|i| (i * 31 % 251) as u8).collect();
                for invert in [false, true] {
                    let expected = to_rgba(format, width as u32, height as u32, stride as u32, &frame, invert).unwrap();
                    let mut data = vec![0; (stride * height).max(width * height * RGBA_BYTES)];
                    data[..frame.len()].copy_from_slice(&frame);
                    let pointer = data.as_ptr();
                    let owned = to_rgba_owned(format, width as u32, height as u32, stride as u32, data, invert).unwrap();
                    assert_eq!(owned, expected, "{format:?} {width}x{height}+{padding} invert={invert}");
                    if stride <= width * RGBA_BYTES {
                        assert_eq!(owned.as_ptr(), pointer, "grown in place: {width}x{height}+{padding}");
                    }
                }
            }
        }
    }

    #[test]
    fn packed_24_bit_frames_expand_to_rgba_with_padding_and_inversion() {
        for format in [wl_shm::Format::Bgr888, wl_shm::Format::Rgb888] {
            let (data, upright) = packed_24(format);
            let flipped: Vec<u8> = upright.as_chunks::<12>().0.iter().rev().flatten().copied().collect();
            for (invert, expected) in [(false, &upright), (true, &flipped)] {
                assert_eq!(&to_rgba(format, 3, 2, 11, &data, invert).unwrap(), expected, "{format:?} invert={invert}");
                let owned = to_rgba_owned(format, 3, 2, 11, data.clone(), invert).unwrap();
                assert_eq!(&owned, expected, "{format:?} invert={invert}");
                assert_eq!(owned.capacity(), owned.len(), "one allocation of the output size");
            }
            // A stride shorter than three bytes per pixel is rejected, not sliced past.
            assert!(to_rgba(format, 3, 2, 8, &data, false).is_err());
            assert!(to_rgba_owned(format, 3, 2, 8, vec![0; 16], false).is_err());
            assert!(to_rgba_owned(format, 3, 2, 11, vec![0; 21], false).is_err());
        }
        // The reported Bgr888 frame: R,G,B in memory, alpha filled in.
        assert_eq!(to_rgba(wl_shm::Format::Bgr888, 1, 1, 3, &[1, 2, 3], false).unwrap(), [1, 2, 3, 255]);
        assert_eq!(to_rgba(wl_shm::Format::Rgb888, 1, 1, 3, &[1, 2, 3], false).unwrap(), [3, 2, 1, 255]);
        // 32-bit layouts by DRM fourcc: alpha kept only where the format has it.
        assert_eq!(to_rgba(wl_shm::Format::Argb8888, 1, 1, 4, &[1, 2, 3, 4], false).unwrap(), [3, 2, 1, 4]);
        assert_eq!(to_rgba(wl_shm::Format::Abgr8888, 1, 1, 4, &[1, 2, 3, 4], false).unwrap(), [1, 2, 3, 4]);
        assert_eq!(to_rgba(wl_shm::Format::Xbgr8888, 1, 1, 4, &[1, 2, 3, 4], false).unwrap(), [1, 2, 3, 255]);
        assert!(to_rgba(wl_shm::Format::Xrgb8888, 2, 1, 7, &[0; 8], false).is_err());
    }

    fn offer(format: wl_shm::Format, width: u32, height: u32, stride: u32) -> ShmOffer {
        ShmOffer { format, layout: PixelLayout::of(format).unwrap(), width, height, stride }
    }

    const TRANSFORMS: [wl_output::Transform; 8] = [
        wl_output::Transform::Normal,
        wl_output::Transform::_90,
        wl_output::Transform::_180,
        wl_output::Transform::_270,
        wl_output::Transform::Flipped,
        wl_output::Transform::Flipped90,
        wl_output::Transform::Flipped180,
        wl_output::Transform::Flipped270,
    ];

    /// Issue 521: whatever way the monitor is turned, a capture is the
    /// picture the person sees, at any format, padding and strip size.
    #[test]
    fn a_rotated_monitor_is_captured_upright() {
        // Upright, 5 wide and 7 high: each pixel says where it belongs.
        let (uw, uh) = (5usize, 7usize);
        let picture: Vec<u8> = (0..uh).flat_map(|y| (0..uw).flat_map(move |x| [x as u8, y as u8, 200, 255])).collect();
        for transform in TRANSFORMS {
            for y_invert in [false, true] {
                let orientation = FrameState { y_invert, ..FrameState::default() }.orientation(orientation_of(transform));
                let (w, h) = orientation.size(uw as u32, uh as u32);
                for (format, bytes) in [(wl_shm::Format::Xrgb8888, 4), (wl_shm::Format::Bgr888, 3)] {
                    let stride = w as usize * bytes + 4;
                    // Paint the monitor's buffer the way the compositor does.
                    let mut raw = vec![0xEE; stride * h as usize];
                    for y in 0..uh {
                        for x in 0..uw {
                            let (bx, by) = placed(transform, x, y, uw, uh);
                            let by = if y_invert { h as usize - 1 - by } else { by };
                            let rgb = &picture[(y * uw + x) * 4..][..3];
                            let px = if bytes == 4 { vec![rgb[2], rgb[1], rgb[0], 0] } else { rgb.to_vec() };
                            raw[by * stride + bx * bytes..][..bytes].copy_from_slice(&px);
                        }
                    }
                    let offer = offer(format, w, h, stride as u32);
                    for part in [1, stride * 2, stride * 100] {
                        let shared = std::fs::File::from(rustix::fs::memfd_create("mandara-test", rustix::fs::MemfdFlags::CLOEXEC).unwrap());
                        std::os::unix::fs::FileExt::write_all_at(&shared, &raw, 0).unwrap();
                        assert_eq!(read_upright(&shared, offer, orientation, part).unwrap(), picture, "{transform:?} {format:?} invert={y_invert} part={part}");
                    }
                }
            }
        }
    }

    /// Where a compositor puts an upright pixel in the buffer of an output
    /// with this transform (wlroots' `wlr_box_transform`, inverted).
    fn placed(transform: wl_output::Transform, x: usize, y: usize, w: usize, h: usize) -> (usize, usize) {
        use wl_output::Transform;
        match transform {
            Transform::_90 => (y, w - 1 - x),
            Transform::_180 => (w - 1 - x, h - 1 - y),
            Transform::_270 => (h - 1 - y, x),
            Transform::Flipped => (w - 1 - x, y),
            Transform::Flipped90 => (y, x),
            Transform::Flipped180 => (x, h - 1 - y),
            Transform::Flipped270 => (h - 1 - y, w - 1 - x),
            _ => (x, y),
        }
    }

    #[test]
    fn stride_is_checked_against_the_real_pixel_size() {
        assert_eq!(offer(wl_shm::Format::Bgr888, 1920, 1080, 5760).size().unwrap(), 5760 * 1080);
        assert_eq!(offer(wl_shm::Format::Rgb888, 1920, 1080, 5764).size().unwrap(), 5764 * 1080);
        assert_eq!(offer(wl_shm::Format::Bgr888, 1920, 1080, 5760).rgba_len(), 1920 * 1080 * 4);
        let short = offer(wl_shm::Format::Bgr888, 1920, 1080, 5759).size().unwrap_err().to_string();
        assert!(short.contains("Bgr888") && short.contains("5759"), "{short}");
        assert!(offer(wl_shm::Format::Xrgb8888, 1920, 1080, 5760).size().is_err());
        assert_eq!(offer(wl_shm::Format::Xrgb8888, 1920, 1080, 7680).size().unwrap(), 7680 * 1080);
        assert!(offer(wl_shm::Format::Bgr888, 0, 1080, 5760).size().is_err());
        assert!(offer(wl_shm::Format::Bgr888, 1920, 0, 5760).size().is_err());
        // Pools are sized in i32; u32 dimensions must not wrap past it.
        assert!(offer(wl_shm::Format::Xrgb8888, u32::MAX / 4, u32::MAX, u32::MAX).size().is_err());
        assert!(offer(wl_shm::Format::Xrgb8888, 32768, 16385, 131072).size().is_err());
    }

    #[test]
    fn a_32_bit_buffer_wins_and_an_unsupported_one_never_does() {
        use wl_shm::Format::{Abgr8888, Bgr888, Rgb565, Rgb888, Xrgb8888};
        let chosen = |offers: &[WEnum<wl_shm::Format>]| {
            let mut frame = FrameState::default();
            for format in offers { frame.offer(*format, 1920, 1080, 7680); }
            frame.chosen().map(|offer| offer.format)
        };
        assert_eq!(chosen(&[WEnum::Value(Bgr888), WEnum::Value(Xrgb8888)]).unwrap(), Xrgb8888);
        assert_eq!(chosen(&[WEnum::Value(Xrgb8888), WEnum::Value(Bgr888)]).unwrap(), Xrgb8888);
        assert_eq!(chosen(&[WEnum::Value(Abgr8888), WEnum::Value(Xrgb8888)]).unwrap(), Abgr8888);
        assert_eq!(chosen(&[WEnum::Value(Bgr888), WEnum::Value(Rgb888)]).unwrap(), Bgr888);
        assert_eq!(chosen(&[WEnum::Value(Bgr888), WEnum::Value(Rgb565), WEnum::Unknown(0x3432_5258)]).unwrap(), Bgr888);
        assert_eq!(chosen(&[WEnum::Value(Rgb565), WEnum::Value(Rgb888)]).unwrap(), Rgb888);
        let named = chosen(&[WEnum::Value(Rgb565), WEnum::Unknown(7)]).unwrap_err().to_string();
        assert!(named.contains("Rgb565"), "{named}");
        assert!(chosen(&[WEnum::Unknown(0x3432_5258)]).unwrap_err().to_string().contains("0x34325258"));
        assert!(chosen(&[]).is_err());
    }

    #[test]
    fn negotiation_waits_for_buffer_done_on_v3_only() {
        let mut frame = FrameState::default();
        assert!(!frame.negotiated(false) && !frame.negotiated(true));
        frame.offer(WEnum::Value(wl_shm::Format::Bgr888), 1920, 1080, 5760);
        assert!(frame.negotiated(false));
        assert!(!frame.negotiated(true), "v3 may still offer a 32-bit buffer");
        frame.buffer_done = true;
        assert!(frame.negotiated(true));
        // An older compositor's only, unsupported offer ends the wait with an error.
        let mut old = FrameState::default();
        old.offer(WEnum::Value(wl_shm::Format::Rgb565), 2, 2, 4);
        assert!(old.negotiated(false) && old.chosen().is_err());
        // A v3 frame with only a dmabuf offer reports that instead of waiting forever.
        let dmabuf_only = FrameState { buffer_done: true, ..FrameState::default() };
        assert!(dmabuf_only.negotiated(true) && dmabuf_only.chosen().is_err());
    }

    #[test]
    fn unavailable_capture_preserves_the_backend_failure() {
        let error = super::fallback_result(Err(anyhow::anyhow!("fixture has no ScreenShot2 service"))).unwrap_err();
        let message = format!("{error:#}");
        assert!(message.contains("wlr-screencopy"));
        assert!(message.contains("fixture has no ScreenShot2 service"));
        assert!(super::fallback_result(Ok(Vec::new())).unwrap().is_empty());
    }

    #[test]
    fn converts_xrgb_and_inverts() {
        // 2×2 XRGB8888 (memory order B,G,R,X), stride 8.
        let data = [10, 20, 30, 0, 40, 50, 60, 0, 70, 80, 90, 0, 100, 110, 120, 0];
        let rgba = to_rgba(wl_shm::Format::Xrgb8888, 2, 2, 8, &data, false).unwrap();
        assert_eq!(&rgba[..4], &[30, 20, 10, 255]);
        let flipped = to_rgba(wl_shm::Format::Xrgb8888, 2, 2, 8, &data, true).unwrap();
        assert_eq!(&flipped[..4], &[90, 80, 70, 255]);
        assert!(to_rgba(wl_shm::Format::Rgb565, 2, 2, 8, &data, false).is_err());
    }

    #[test]
    fn crops_in_logical_space() {
        let cap = Capture { output: "X".into(), logical: (0, 0, 2, 2), width: 4, height: 4, rgba: vec![255; 64] };
        assert_eq!(cap.scale(), 2.0);
        let img = cap.crop_logical(0.5, 0.5, 1.0, 1.0);
        assert_eq!(img.dimensions(), (2, 2));
    }

    #[test]
    #[ignore = "requires a marked private Wayland sandbox"]
    fn live_capture_if_available() {
        use std::os::unix::fs::{FileTypeExt as _, MetadataExt as _};
        let runtime = std::path::PathBuf::from(std::env::var_os("XDG_RUNTIME_DIR").unwrap()).canonicalize().unwrap();
        assert!(runtime.starts_with("/tmp") || runtime.starts_with("/var/tmp"));
        assert_eq!(std::fs::metadata(&runtime).unwrap().mode() & 0o777, 0o700);
        assert!(runtime.join(".mandara-sandbox").is_file());
        assert_eq!(std::env::var("DBUS_SYSTEM_BUS_ADDRESS").as_deref(), Ok("unix:path=/nonexistent"));
        assert_eq!(std::env::var("DBUS_SESSION_BUS_ADDRESS").unwrap(), format!("unix:path={}/bus", runtime.display()));
        let display = std::env::var("WAYLAND_DISPLAY").unwrap();
        assert!(matches!(std::path::Path::new(&display).components().collect::<Vec<_>>().as_slice(), [std::path::Component::Normal(_)]));
        assert!(std::fs::symlink_metadata(runtime.join(display)).unwrap().file_type().is_socket());
        let caps = capture_all().unwrap();
        assert!(!caps.is_empty());
        assert!(caps.iter().all(|c| c.rgba.len() == c.width as usize * c.height as usize * RGBA_BYTES));
    }
}
