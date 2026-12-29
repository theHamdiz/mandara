//! Window thumbnails over `ext-image-copy-capture-v1` with
//! `ext-foreign-toplevel-image-capture-source-v1` sources: each window's
//! own contents (even when covered or on another workspace), copied into a
//! shared-memory buffer and downscaled. Used by the Alt-Tab switcher.

use std::io::{Read as _, Seek as _, SeekFrom};
use std::os::fd::AsFd;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::{Duration, Instant};

use anyhow::{Context as _, Result, bail};
use wayland_client::globals::{GlobalListContents, registry_queue_init};
use wayland_client::protocol::{wl_buffer, wl_registry, wl_shm, wl_shm_pool};
use wayland_client::{Connection, Dispatch, QueueHandle, WEnum, event_created_child};
use wayland_protocols::ext::foreign_toplevel_list::v1::client::{ext_foreign_toplevel_handle_v1 as ext_handle, ext_foreign_toplevel_list_v1 as ext_list};
use wayland_protocols::ext::image_capture_source::v1::client::{ext_foreign_toplevel_image_capture_source_manager_v1 as source_manager, ext_image_capture_source_v1 as source};
use wayland_protocols::ext::image_copy_capture::v1::client::{ext_image_copy_capture_frame_v1 as frame, ext_image_copy_capture_manager_v1 as copy_manager, ext_image_copy_capture_session_v1 as session};

/// A whole batch gives up after this long (a stuck window never blocks the
/// switcher).
const BATCH_TIMEOUT: Duration = Duration::from_millis(1500);
/// Windows copied at the same time (each holds a full-size buffer until it
/// is downscaled).
const CONCURRENT: usize = 2;

/// A window to capture, identified the way both window lists report it.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Target {
    pub app_id: String,
    pub title: String,
}

/// Matches targets to listed windows: same app id and title, the n-th
/// target with a given pair taking the n-th window with it.
pub fn match_targets(targets: &[Target], listed: &[(String, String)]) -> Vec<Option<usize>> {
    let mut used = vec![false; listed.len()];
    targets
        .iter()
        .map(|t| {
            let hit = listed.iter().enumerate().position(|(i, (a, ti))| !used[i] && *a == t.app_id && *ti == t.title).or_else(|| {
                // Titles change fast (terminals, players): fall back to the app id.
                listed.iter().enumerate().position(|(i, (a, _))| !used[i] && *a == t.app_id)
            });
            if let Some(i) = hit {
                used[i] = true;
            }
            hit
        })
        .collect()
}

/// Which listed window each of `wanted` (indices into `windows`, all that
/// are open) is, where that is certain: `(window, listed)`. Two windows of
/// one app with the same title can't be told apart, so neither is matched. A
/// title that changed between the two lists is no obstacle while only one
/// window of its app is left over in both.
pub fn match_known(windows: &[Target], wanted: &[usize], listed: &[(String, String)]) -> Vec<(usize, usize)> {
    let same = |t: &Target, (app_id, title): &(String, String)| t.app_id == *app_id && t.title == *title;
    let exact = |t: &Target| listed.iter().any(|l| same(t, l));
    let stale = |l: &(String, String)| !windows.iter().any(|t| same(t, l));
    let only = |mut found: Box<dyn Iterator<Item = usize> + '_>| found.next().filter(|_| found.next().is_none());
    wanted
        .iter()
        .filter_map(|&w| {
            let t = windows.get(w)?;
            let (mine, theirs): (Box<dyn Iterator<Item = usize>>, Box<dyn Iterator<Item = usize>>) = if exact(t) {
                (
                    Box::new(windows.iter().enumerate().filter(|(_, o)| *o == t).map(|(i, _)| i)),
                    Box::new(listed.iter().enumerate().filter(|(_, l)| same(t, l)).map(|(i, _)| i)),
                )
            } else {
                (
                    Box::new(windows.iter().enumerate().filter(|(_, o)| o.app_id == t.app_id && !exact(o)).map(|(i, _)| i)),
                    Box::new(listed.iter().enumerate().filter(|(_, l)| l.0 == t.app_id && stale(l)).map(|(i, _)| i)),
                )
            };
            only(mine)?;
            Some((w, only(theirs)?))
        })
        .collect()
}

/// Largest size that fits in `max_w × max_h` keeping the aspect ratio.
pub fn fit(w: u32, h: u32, max_w: u32, max_h: u32) -> (u32, u32) {
    if w == 0 || h == 0 {
        return (1, 1);
    }
    let k = (max_w as f32 / w as f32).min(max_h as f32 / h as f32).min(1.0);
    (((w as f32 * k).round() as u32).max(1), ((h as f32 * k).round() as u32).max(1))
}

#[derive(Default)]
struct ListedWindow {
    app_id: String,
    title: String,
}

#[derive(Default, Clone, Copy, PartialEq, Eq)]
enum Phase {
    #[default]
    Waiting,
    Ready,
    Failed,
}

#[derive(Default)]
struct Job {
    size: Option<(u32, u32)>,
    formats: Vec<wl_shm::Format>,
    constraints_done: bool,
    stopped: bool,
    phase: Phase,
}

struct State {
    listed: Vec<(ext_handle::ExtForeignToplevelHandleV1, ListedWindow)>,
    jobs: Vec<Job>,
}

impl Dispatch<wl_registry::WlRegistry, GlobalListContents> for State {
    fn event(_: &mut Self, _: &wl_registry::WlRegistry, _: wl_registry::Event, _: &GlobalListContents, _: &Connection, _: &QueueHandle<Self>) {}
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
impl Dispatch<ext_list::ExtForeignToplevelListV1, ()> for State {
    fn event(state: &mut Self, _: &ext_list::ExtForeignToplevelListV1, event: ext_list::Event, _: &(), _: &Connection, _: &QueueHandle<Self>) {
        if let ext_list::Event::Toplevel { toplevel } = event {
            state.listed.push((toplevel, ListedWindow::default()));
        }
    }

    event_created_child!(State, ext_list::ExtForeignToplevelListV1, [
        ext_list::EVT_TOPLEVEL_OPCODE => (ext_handle::ExtForeignToplevelHandleV1, ()),
    ]);
}
impl Dispatch<ext_handle::ExtForeignToplevelHandleV1, ()> for State {
    fn event(state: &mut Self, proxy: &ext_handle::ExtForeignToplevelHandleV1, event: ext_handle::Event, _: &(), _: &Connection, _: &QueueHandle<Self>) {
        let Some((_, w)) = state.listed.iter_mut().find(|(h, _)| h == proxy) else { return };
        match event {
            ext_handle::Event::AppId { app_id } => w.app_id = app_id,
            ext_handle::Event::Title { title } => w.title = title,
            _ => {}
        }
    }
}
impl Dispatch<source_manager::ExtForeignToplevelImageCaptureSourceManagerV1, ()> for State {
    fn event(_: &mut Self, _: &source_manager::ExtForeignToplevelImageCaptureSourceManagerV1, _: source_manager::Event, _: &(), _: &Connection, _: &QueueHandle<Self>) {}
}
impl Dispatch<source::ExtImageCaptureSourceV1, ()> for State {
    fn event(_: &mut Self, _: &source::ExtImageCaptureSourceV1, _: source::Event, _: &(), _: &Connection, _: &QueueHandle<Self>) {}
}
impl Dispatch<copy_manager::ExtImageCopyCaptureManagerV1, ()> for State {
    fn event(_: &mut Self, _: &copy_manager::ExtImageCopyCaptureManagerV1, _: copy_manager::Event, _: &(), _: &Connection, _: &QueueHandle<Self>) {}
}
impl Dispatch<session::ExtImageCopyCaptureSessionV1, usize> for State {
    fn event(state: &mut Self, _: &session::ExtImageCopyCaptureSessionV1, event: session::Event, job: &usize, _: &Connection, _: &QueueHandle<Self>) {
        let Some(j) = state.jobs.get_mut(*job) else { return };
        match event {
            session::Event::BufferSize { width, height } => j.size = Some((width, height)),
            session::Event::ShmFormat { format: WEnum::Value(f) } => j.formats.push(f),
            session::Event::Done => j.constraints_done = true,
            session::Event::Stopped => {
                j.stopped = true;
                if j.phase == Phase::Waiting {
                    j.phase = Phase::Failed;
                }
            }
            _ => {}
        }
    }
}
impl Dispatch<frame::ExtImageCopyCaptureFrameV1, usize> for State {
    fn event(state: &mut Self, _: &frame::ExtImageCopyCaptureFrameV1, event: frame::Event, job: &usize, _: &Connection, _: &QueueHandle<Self>) {
        let Some(j) = state.jobs.get_mut(*job) else { return };
        match event {
            frame::Event::Ready => j.phase = Phase::Ready,
            frame::Event::Failed { .. } => j.phase = Phase::Failed,
            _ => {}
        }
    }
}

/// A full-size copy in flight.
struct Copy {
    file: std::fs::File,
    width: u32,
    height: u32,
    stride: u32,
    format: wl_shm::Format,
    buffer: wl_buffer::WlBuffer,
    pool: wl_shm_pool::WlShmPool,
    frame: frame::ExtImageCopyCaptureFrameV1,
}

/// The opaque 32-bit formats first, then the alpha ones, then packed 24-bit
/// (some drivers offer only `Bgr888`).
const FORMAT_PREFERENCE: [wl_shm::Format; 6] = [
    wl_shm::Format::Xrgb8888,
    wl_shm::Format::Argb8888,
    wl_shm::Format::Xbgr8888,
    wl_shm::Format::Abgr8888,
    wl_shm::Format::Bgr888,
    wl_shm::Format::Rgb888,
];

fn pick_format(formats: &[wl_shm::Format]) -> Result<(wl_shm::Format, crate::screencopy::PixelLayout)> {
    match FORMAT_PREFERENCE.into_iter().filter(|f| formats.contains(f)).find_map(|f| crate::screencopy::PixelLayout::of(f).map(|layout| (f, layout))) {
        Some(chosen) => Ok(chosen),
        None => match formats.first() {
            Some(format) => bail!("unsupported window capture shm format {format:?}"),
            None => bail!("the compositor offered no shared-memory window capture format"),
        },
    }
}

fn start_copy(shm: &wl_shm::WlShm, s: &session::ExtImageCopyCaptureSessionV1, job: &Job, index: usize, qh: &QueueHandle<State>) -> Result<Copy> {
    let (width, height) = job.size.context("no buffer size")?;
    let (format, layout) = pick_format(&job.formats)?;
    let stride = width.checked_mul(u32::from(layout.bytes)).context("window capture row overflow")?;
    let len = u64::from(stride) * u64::from(height);
    anyhow::ensure!(width > 0 && height > 0 && len <= i32::MAX as u64, "invalid window capture dimensions: {width}x{height}");
    let fd = rustix::fs::memfd_create("mandara-window-capture", rustix::fs::MemfdFlags::CLOEXEC)?;
    let file = std::fs::File::from(fd);
    file.set_len(len)?;
    let pool = shm.create_pool(file.as_fd(), len as i32, qh, ());
    let buffer = pool.create_buffer(0, width as i32, height as i32, stride as i32, format, qh, ());
    let frame = s.create_frame(qh, index);
    frame.attach_buffer(&buffer);
    frame.damage_buffer(0, 0, width as i32, height as i32);
    frame.capture();
    Ok(Copy { file, width, height, stride, format, buffer, pool, frame })
}

/// Read a completed shm frame, release its Wayland resources and fit the owned pixels to the preview limit.
fn finish_copy(mut c: Copy, max: (u32, u32)) -> Result<image::RgbaImage> {
    // Room for the RGBA result too, so a 24-bit frame grows in place
    // (zeroed pages past the frame cost nothing until written).
    let len = c.stride as usize * c.height as usize;
    let mut data = vec![0u8; len.max(c.width as usize * c.height as usize * crate::screencopy::RGBA_BYTES)];
    c.file.seek(SeekFrom::Start(0))?;
    c.file.read_exact(&mut data[..len])?;
    c.frame.destroy();
    c.buffer.destroy();
    c.pool.destroy();
    let rgba = crate::screencopy::to_rgba_owned(c.format, c.width, c.height, c.stride, data, false)?;
    let full = image::RgbaImage::from_raw(c.width, c.height, rgba).context("bad frame size")?;
    Ok(fit_image(full, max))
}

/// Keeps an already-small frame's allocation; larger frames are downscaled.
fn fit_image(full: image::RgbaImage, max: (u32, u32)) -> image::RgbaImage {
    let (w, h) = fit(full.width(), full.height(), max.0, max.1);
    if full.dimensions() == (w, h) { full } else { image::imageops::thumbnail(&full, w, h) }
}

/// Captures thumbnails (each fitting `max_w × max_h` physical pixels) of
/// `targets`, handing each successful frame to `on_ready` as soon as it is made.
/// Ownership moves to the consumer; the batch retains no completed pixels.
///
/// The batch stops early, starting no further capture and copying no
/// further pixels, once `cancel` is set (checked before each window) or
/// `on_ready` returns `false` (nobody takes the frames any more).
pub fn capture_windows(targets: &[Target], max: (u32, u32), paint_cursor: bool, cancel: &AtomicBool, on_ready: impl FnMut(usize, image::RgbaImage) -> bool) -> Result<()> {
    if targets.is_empty() {
        return Ok(());
    }
    let matches = |listed: &[(String, String)]| match_targets(targets, listed).into_iter().enumerate().filter_map(|(t, m)| m.map(|i| (t, i))).collect();
    capture(matches, max, paint_cursor, cancel, on_ready)
}

/// Like [`capture_windows`] for `wanted` of all the open `windows`, leaving
/// out the ones that can't be told from another ([`match_known`]). `on_ready`
/// gets the index in `windows`.
pub fn capture_known(windows: &[Target], wanted: &[usize], max: (u32, u32), cancel: &AtomicBool, on_ready: impl FnMut(usize, image::RgbaImage) -> bool) -> Result<()> {
    capture(|listed| match_known(windows, wanted, listed), max, false, cancel, on_ready)
}

/// `matches`: which of the listed windows to capture, each as what.
fn capture(matches: impl FnOnce(&[(String, String)]) -> Vec<(usize, usize)>, max: (u32, u32), paint_cursor: bool, cancel: &AtomicBool, mut on_ready: impl FnMut(usize, image::RgbaImage) -> bool) -> Result<()> {
    let cancelled = || cancel.load(Ordering::Acquire);
    if cancelled() {
        return Ok(());
    }
    let conn = Connection::connect_to_env().context("connecting to Wayland")?;
    let (globals, mut queue) = registry_queue_init::<State>(&conn)?;
    let qh = queue.handle();
    let shm: wl_shm::WlShm = globals.bind(&qh, 1..=1, ()).context("wl_shm")?;
    let list: ext_list::ExtForeignToplevelListV1 = globals.bind(&qh, 1..=1, ()).context("ext_foreign_toplevel_list_v1")?;
    let sources: source_manager::ExtForeignToplevelImageCaptureSourceManagerV1 = globals.bind(&qh, 1..=1, ()).context("ext_foreign_toplevel_image_capture_source_manager_v1")?;
    let copier: copy_manager::ExtImageCopyCaptureManagerV1 = globals.bind(&qh, 1..=1, ()).context("ext_image_copy_capture_manager_v1")?;
    let mut state = State { listed: Vec::new(), jobs: Vec::new() };
    // Two round trips: the handles, then their app id / title / done.
    queue.roundtrip(&mut state)?;
    queue.roundtrip(&mut state)?;
    let listed: Vec<(String, String)> = state.listed.iter().map(|(_, w)| (w.app_id.clone(), w.title.clone())).collect();
    // Processed in small waves so only a few full-size buffers exist at once.
    let wanted = matches(&listed);
    let options = if paint_cursor { copy_manager::Options::PaintCursors } else { copy_manager::Options::empty() };
    let deadline = Instant::now() + BATCH_TIMEOUT;
    let mut stopped = false;
    for wave in wanted.chunks(CONCURRENT) {
        let mut sessions = Vec::new();
        for (t, listed_index) in wave {
            if cancelled() {
                stopped = true;
                break;
            }
            let index = state.jobs.len();
            state.jobs.push(Job::default());
            let src = sources.create_source(&state.listed[*listed_index].0, &qh, ());
            let s = copier.create_session(&src, options, &qh, index);
            sessions.push((*t, index, src, s, None::<Copy>));
        }
        loop {
            if Instant::now() > deadline || cancelled() {
                break;
            }
            queue.roundtrip(&mut state)?;
            for (_, index, _, s, copy) in sessions.iter_mut() {
                let job = &state.jobs[*index];
                if copy.is_none() && job.constraints_done && job.phase == Phase::Waiting && !job.stopped {
                    match start_copy(&shm, s, job, *index, &qh) {
                        Ok(c) => *copy = Some(c),
                        Err(err) => {
                            tracing::debug!("window capture: {err:#}");
                            state.jobs[*index].phase = Phase::Failed;
                        }
                    }
                }
            }
            if sessions.iter().all(|(_, index, ..)| state.jobs[*index].phase != Phase::Waiting) {
                break;
            }
        }
        for (t, index, src, s, copy) in sessions {
            stopped |= cancelled();
            if !stopped
                && state.jobs[index].phase == Phase::Ready
                && let Some(c) = copy
            {
                match finish_copy(c, max) {
                    Ok(img) => stopped = !on_ready(t, img),
                    Err(err) => tracing::debug!("window capture: {err:#}"),
                }
            } else if let Some(c) = copy {
                c.frame.destroy();
                c.buffer.destroy();
                c.pool.destroy();
            }
            s.destroy();
            src.destroy();
        }
        if stopped {
            break;
        }
    }
    for (h, _) in &state.listed {
        h.destroy();
    }
    list.stop();
    let _ = conn.flush();
    if wanted.is_empty() {
        bail!("no listed window matched");
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn target(a: &str, ti: &str) -> Target {
        Target { app_id: a.into(), title: ti.into() }
    }

    /// A picture is only ever shown for the window it is of.
    #[test]
    fn a_window_that_could_be_another_is_not_matched() {
        let all = [target("term", "~"), target("term", "~"), target("term", "log"), target("web", "old title"), target("note", "gone")];
        let listed = [("web", "new title"), ("term", "~"), ("term", "log"), ("term", "~")].map(|(a, t)| (a.to_string(), t.to_string()));
        assert_eq!(match_known(&all, &[1], &listed), [], "either terminal");
        assert_eq!(match_known(&all, &[2, 0, 3, 4, 9], &listed), [(2, 2), (3, 0)]);
        // Two titles changed at once: no telling which is which.
        let moved = [("term", "a"), ("term", "b"), ("term", "log")].map(|(a, t)| (a.to_string(), t.to_string()));
        assert_eq!(match_known(&all[..3], &[0, 1, 2], &moved), [(2, 2)]);
    }

    #[test]
    fn targets_match_by_app_and_title_then_app() {
        let listed = vec![("term".to_string(), "a".to_string()), ("term".to_string(), "b".to_string()), ("web".to_string(), "x".to_string())];
        assert_eq!(match_targets(&[target("term", "b"), target("term", "zzz"), target("web", "y"), target("nope", "")], &listed), vec![Some(1), Some(0), Some(2), None]);
    }

    #[test]
    fn small_thumbnails_keep_their_pixels_without_a_second_allocation() {
        let full = image::RgbaImage::from_pixel(200, 100, image::Rgba([31, 82, 173, 255]));
        let pointer = full.as_ptr();
        let small = fit_image(full, (640, 400));
        assert_eq!(small.as_ptr(), pointer);
        assert_eq!(small.dimensions(), (200, 100));
        let resized = fit_image(small, (100, 100));
        assert_eq!(resized.dimensions(), (100, 50));
        assert!(resized.pixels().all(|pixel| pixel.0 == [31, 82, 173, 255]));
    }

    /// 32-bit formats win over packed 24-bit ones whatever order the session
    /// lists them in; a session offering only 24-bit (some drivers) still
    /// captures, and one with nothing readable names what it offered.
    #[test]
    fn formats_prefer_32_bit_and_fall_back_to_24_bit() {
        use wl_shm::Format::{Abgr8888, Bgr888, Rgb565, Rgb888, Xrgb8888};
        assert_eq!(pick_format(&[Bgr888, Abgr8888]).unwrap().0, Abgr8888);
        assert_eq!(pick_format(&[Abgr8888, Xrgb8888]).unwrap().0, Xrgb8888);
        let (format, layout) = pick_format(&[Rgb565, Rgb888, Bgr888]).unwrap();
        assert_eq!((format, layout.bytes), (Bgr888, 3));
        assert!(pick_format(&[Rgb565]).unwrap_err().to_string().contains("Rgb565"));
        assert!(pick_format(&[]).is_err());
    }

    /// A batch cancelled before it starts (the switcher's plugin was
    /// switched off) opens no Wayland connection and copies nothing.
    #[test]
    fn a_cancelled_batch_captures_nothing() {
        let mut delivered = 0;
        let cancel = AtomicBool::new(true);
        let result = capture_windows(&[target("no-such-app.mandara-test", "")], (64, 64), false, &cancel, |_, _| {
            delivered += 1;
            true
        });
        assert!(result.is_ok(), "stopping is not a failure: {result:?}");
        assert_eq!(delivered, 0);
    }

    #[test]
    fn thumbnails_keep_aspect() {
        assert_eq!(fit(3840, 2160, 480, 300), (480, 270));
        assert_eq!(fit(100, 400, 480, 300), (75, 300));
        assert_eq!(fit(200, 100, 480, 300), (200, 100), "never upscales");
        assert_eq!(fit(0, 10, 4, 4), (1, 1));
    }
}
