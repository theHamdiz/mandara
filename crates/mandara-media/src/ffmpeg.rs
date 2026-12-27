//! Decode any clip ffmpeg can read, optionally through VA-API, into the
//! same YUV pictures the AV1 player produces.
//!
//! Used when the file is not AV1, when Auto picked a hardware codec the
//! pure-Rust decoder does not cover, or when a converted copy is H.264 /
//! VP9. The ffmpeg process is the decoder; dropping the stream kills it.

use std::io::Read;
use std::os::unix::process::CommandExt as _;
use std::path::Path;
use std::process::{Child, Command, Output, Stdio};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use super::ClipInfo;
use super::av1::{Picture, Planes};
use super::hw::{self, Codec};
use super::yuv::Matrix;

/// Longest ffprobe listing kept.
const MAX_PROBE: usize = 8 * 1024;
/// Longest a metadata probe or a VA-API listing may run. A stuck ffprobe,
/// vainfo or ffmpeg must not freeze wallpaper playback.
pub(crate) const PROBE_TIMEOUT: Duration = Duration::from_secs(5);
/// How often a probe is checked while it runs.
const PROBE_POLL: Duration = Duration::from_millis(20);
/// ffmpeg is asked for 8-bit 4:2:0 so conversion stays on the existing path.
const PIX_FMT: &str = "yuv420p";
/// The same picture as a GPU holds it: `Y`, then `U` and `V` in pairs.
const PAIRED_FMT: &str = "nv12";

/// ffmpeg gives a freed picture back at once instead of keeping it in one
/// of many arenas.
const HELPER_MALLOC: [(&str, &str); 2] = [("MALLOC_ARENA_MAX", "1"), ("MALLOC_MMAP_THRESHOLD_", "262144")];

/// Pixels per second above which software decoding gets more threads:
/// 1080p60 and 4K30.
const THREAD_STEPS: [(u64, usize); 2] = [(1920 * 1080 * 60, 2), (3840 * 2160 * 30, 4)];
const MOST_THREADS: usize = 8;

/// Threads that keep a clip in real time in software with room to spare.
fn software_threads(probe: &Probe) -> usize {
    let rate = u64::from(probe.width) * u64::from(probe.height) * (probe.fps.ceil().max(1.0) as u64);
    let wanted = THREAD_STEPS.iter().find(|(most, _)| rate <= *most).map_or(MOST_THREADS, |(_, n)| *n);
    wanted.min(std::thread::available_parallelism().map_or(1, |n| n.get()))
}

/// What ffprobe says about the first real video stream (`V:0`, which skips
/// an attached picture such as cover art).
#[derive(Clone, Debug, PartialEq)]
pub struct Probe {
    pub codec: Option<Codec>,
    pub codec_name: String,
    pub width: u32,
    pub height: u32,
    pub fps: f32,
    pub duration: Option<Duration>,
    /// Display rotation in degrees. VA-API frames arrive unrotated, so
    /// decode applies this itself; software ffmpeg autorotates.
    pub rotation: i32,
    /// How the frames can be taken without ffmpeg touching their pixels;
    /// `None` when it has to turn, resize or convert them.
    pub plain: Option<Matrix>,
}

/// Runs `cmd` and returns its output, or kills it after `timeout`.
pub(crate) fn command_output(cmd: &mut Command, timeout: Duration) -> Result<Output, String> {
    command_output_until(cmd, timeout, None, None)
}

/// [`command_output`] that a covered desktop can stop. The child PID is
/// published on `watch` so dropping the stream kills it, and the slot is
/// cleared under that lock before the caller starts the decoder.
fn command_output_until(
    cmd: &mut Command,
    timeout: Duration,
    stop: Option<&AtomicBool>,
    watch: Option<&Arc<Mutex<Option<u32>>>>,
) -> Result<Output, String> {
    if stop.is_some_and(|stop| stop.load(Ordering::Relaxed)) {
        return Err("stopped".into());
    }
    cmd.stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped());
    #[cfg(any(target_os = "linux", target_os = "freebsd"))]
    {
        use std::os::unix::process::CommandExt as _;
        let parent = std::process::id();
        // SAFETY: only async-signal-safe calls between fork and exec.
        unsafe { cmd.pre_exec(move || parent_death(parent)) };
    }
    let mut child = cmd.spawn().map_err(|e| e.to_string())?;
    if let Some(watch) = watch
        && let Ok(mut held) = watch.lock()
    {
        *held = Some(child.id());
    }
    let mut stdout = child.stdout.take();
    let mut stderr = child.stderr.take();
    let started = Instant::now();
    let status = loop {
        if stop.is_some_and(|stop| stop.load(Ordering::Relaxed)) {
            reap_watched(&mut child, watch);
            return Err("stopped".into());
        }
        // Hold the slot while reaping so a stream drop cannot SIGKILL a
        // PID that has already been reused.
        let mut guard = watch.and_then(|slot| slot.lock().ok());
        match child.try_wait() {
            Ok(Some(status)) => {
                if let Some(held) = guard.as_mut() {
                    **held = None;
                }
                break status;
            }
            Ok(None) if started.elapsed() >= timeout => {
                let _ = child.kill();
                let _ = child.wait();
                if let Some(held) = guard.as_mut() {
                    **held = None;
                }
                return Err("timed out".into());
            }
            Ok(None) => {
                drop(guard);
                std::thread::sleep(PROBE_POLL);
            }
            Err(e) => {
                if let Some(held) = guard.as_mut() {
                    **held = None;
                }
                return Err(e.to_string());
            }
        }
    };
    let mut out = Vec::new();
    let mut err = Vec::new();
    if let Some(pipe) = stdout.as_mut() {
        pipe.read_to_end(&mut out).map_err(|e| e.to_string())?;
    }
    if let Some(pipe) = stderr.as_mut() {
        pipe.read_to_end(&mut err).map_err(|e| e.to_string())?;
    }
    Ok(Output {
        status,
        stdout: out,
        stderr: err,
    })
}

fn reap_watched(child: &mut Child, watch: Option<&Arc<Mutex<Option<u32>>>>) {
    let _guard = watch.and_then(|slot| slot.lock().ok());
    let _ = child.kill();
    let _ = child.wait();
    if let Some(mut held) = _guard {
        *held = None;
    } else {
        clear_watch(watch);
    }
}

fn clear_watch(watch: Option<&Arc<Mutex<Option<u32>>>>) {
    if let Some(watch) = watch
        && let Ok(mut held) = watch.lock()
    {
        *held = None;
    }
}

/// Reads codec, size and rate (blocking, bounded by [`PROBE_TIMEOUT`]).
pub fn probe(path: &Path) -> Result<Probe, String> {
    probe_until(path, None, None)
}

/// [`probe`] that stops when `stop` is set and publishes the ffprobe child
/// on `watch` until it has been reaped.
pub fn probe_until(
    path: &Path,
    stop: Option<&AtomicBool>,
    watch: Option<&Arc<Mutex<Option<u32>>>>,
) -> Result<Probe, String> {
    if stop.is_some_and(|stop| stop.load(Ordering::Relaxed)) {
        return Err("stopped".into());
    }
    let known = Stamp::of(path);
    if let Some(probe) = known.as_ref().and_then(|stamp| PROBED.lock().ok()?.iter().find(|(s, _)| s == stamp).map(|(_, p)| p.clone())) {
        return Ok(probe);
    }
    let (_, ffprobe) = hw::ffmpeg_tools().ok_or_else(|| "ffmpeg is not installed".to_string())?;
    let mut cmd = Command::new(ffprobe);
    cmd.args([
        "-v",
        "error",
        "-select_streams",
        "V:0",
        "-show_entries",
        "stream=codec_name,width,height,pix_fmt,color_range,color_space,avg_frame_rate,duration:stream_side_data=rotation:stream_tags=rotate",
        "-of",
        "default=nw=1",
    ])
    .arg(ffmpeg_input(path));
    let out = command_output_until(&mut cmd, PROBE_TIMEOUT, stop, watch)
        .map_err(|e| format!("ffprobe could not run: {e}"))?;
    if !out.status.success() {
        return Err(short(&out.stderr));
    }
    let text = String::from_utf8_lossy(&out.stdout);
    let probe = parse_probe(&text).ok_or_else(|| format!("ffprobe: {}", text.trim()))?;
    // Not if the file changed meanwhile.
    if let Some(stamp) = known.filter(|stamp| Stamp::of(path).as_ref() == Some(stamp))
        && let Ok(mut probed) = PROBED.lock()
    {
        probed.retain(|(s, _)| s.path != stamp.path);
        if probed.len() >= MAX_PROBED {
            probed.remove(0);
        }
        probed.push((stamp, probe.clone()));
    }
    Ok(probe)
}

/// A file as it was when it was probed. Another one put in its place is
/// told apart even when it kept the length and the modification time.
#[derive(PartialEq)]
struct Stamp {
    path: std::path::PathBuf,
    /// Device and inode.
    file: (u64, u64),
    len: u64,
    modified: Option<std::time::SystemTime>,
    /// When the file was last touched in any way, in seconds and nanoseconds.
    changed: (i64, i64),
}

impl Stamp {
    fn of(path: &Path) -> Option<Self> {
        use std::os::unix::fs::MetadataExt as _;
        let meta = std::fs::metadata(path).ok()?;
        Some(Self { path: ffmpeg_input(path), file: (meta.dev(), meta.ino()), len: meta.len(), modified: meta.modified().ok(), changed: (meta.ctime(), meta.ctime_nsec()) })
    }
}

/// What ffprobe said about the clips asked about last (oldest first): each
/// run is a process of its own, and every wallpaper change asks again.
/// Failures are not kept, so a copy still being written is looked at again.
static PROBED: Mutex<Vec<(Stamp, Probe)>> = Mutex::new(Vec::new());
const MAX_PROBED: usize = 64;

/// ffprobe's `name=value` lines. A quarter turn swaps the size ffmpeg's
/// autorotate will decode.
pub fn parse_probe(text: &str) -> Option<Probe> {
    let get = |name: &str| text.lines().filter_map(|line| line.trim().split_once('=')).find(|(k, _)| *k == name).map(|(_, v)| v.trim());
    let codec_name = get("codec_name")?.to_string();
    let (width, height): (u32, u32) = (get("width")?.parse().ok()?, get("height")?.parse().ok()?);
    let rotation = text
        .lines()
        .filter_map(|line| line.trim().split_once('='))
        .filter(|(k, _)| matches!(*k, "rotation" | "TAG:rotate"))
        .find_map(|(_, v)| v.trim().parse::<f32>().ok())
        .map_or(0, |deg| deg.round() as i32);
    let plain = (get("pix_fmt") == Some(PIX_FMT)
        && rotation == 0
        && width % 2 == 0
        && height % 2 == 0
        && matches!(get("color_range"), Some("tv" | "unknown" | "N/A")))
    .then(|| match get("color_space") {
        Some("bt709") => Some(Matrix::Bt709),
        // ffmpeg takes a clip that doesn't say for one of these.
        Some("smpte170m" | "bt470bg" | "unknown" | "N/A") => Some(Matrix::Bt601),
        _ => None,
    })
    .flatten();
    let (width, height) = display_size(width, height, rotation);
    Some(Probe {
        codec: Codec::parse(&codec_name),
        codec_name,
        width,
        height,
        fps: parse_rate(get("avg_frame_rate").unwrap_or("0/1")),
        duration: get("duration").and_then(|d| d.parse::<f64>().ok()).filter(|d| *d > 0.0 && d.is_finite()).map(Duration::from_secs_f64),
        rotation,
        plain,
    })
}

/// Filters after a VA-API download. Hardware frames skip ffmpeg's
/// autorotate, so a phone clip is turned here before it is scaled to the
/// display size. `transpose=cclock` matches software autorotate for a
/// stored +90°, and `transpose=clock` matches −90°.
pub fn vaapi_filters(width: usize, height: usize, rotation: i32) -> String {
    let turn = match rotation.rem_euclid(360) {
        90 => "transpose=cclock,",
        180 => "hflip,vflip,",
        270 => "transpose=clock,",
        _ => "",
    };
    format!(
        "hwdownload,format=nv12,format={PIX_FMT},{turn}scale={width}:{height}:out_color_matrix=bt709"
    )
}

pub use super::display_size;

fn parse_rate(raw: &str) -> f32 {
    let raw = raw.trim();
    if let Some((n, d)) = raw.split_once('/') {
        let n: f32 = n.parse().unwrap_or(0.0);
        let d: f32 = d.parse().unwrap_or(1.0);
        if d > 0.0 { n / d } else { 0.0 }
    } else {
        raw.parse().unwrap_or(0.0)
    }
}

impl Probe {
    pub fn info(&self) -> ClipInfo {
        ClipInfo {
            width: self.width,
            height: self.height,
            fps: self.fps,
            duration: self.duration,
            codec_config: Vec::new(),
            rotation: 0,
        }
    }
}

/// A looping ffmpeg decode of `path`.
pub struct Decode {
    child: Child,
    width: usize,
    height: usize,
    step: Duration,
    pts: Duration,
    /// The picture being read. None is held between pictures.
    filling: Option<Planes>,
    /// Chroma arrives as pairs (what a GPU hands out) instead of planes.
    paired: bool,
    matrix: Matrix,
    /// Set while a [`crate::player::FrameStream`] may kill this child on drop.
    watch: Option<std::sync::Arc<std::sync::Mutex<Option<u32>>>>,
}

impl Decode {
    /// Starts decoding `path`, looping, optionally with VA-API.
    pub fn spawn(path: &Path, vaapi: bool) -> Result<(Self, ClipInfo), String> {
        Self::start(path, vaapi, None, None)
    }

    /// Like [`Decode::spawn`], and publishes the child PID so a stream drop
    /// can kill it while a read is blocked. The PID is published before
    /// this returns, so a drop cannot race the first read.
    pub fn spawn_watched(
        path: &Path,
        vaapi: bool,
        slot: std::sync::Arc<std::sync::Mutex<Option<u32>>>,
    ) -> Result<(Self, ClipInfo), String> {
        Self::start(path, vaapi, Some(slot), None)
    }

    /// [`Self::spawn_watched`], and the initial ffprobe stops with `stop`.
    pub fn spawn_watched_until(
        path: &Path,
        vaapi: bool,
        slot: Arc<Mutex<Option<u32>>>,
        stop: &AtomicBool,
    ) -> Result<(Self, ClipInfo), String> {
        Self::start(path, vaapi, Some(slot), Some(stop))
    }

    fn start(
        path: &Path,
        vaapi: bool,
        slot: Option<Arc<Mutex<Option<u32>>>>,
        stop: Option<&AtomicBool>,
    ) -> Result<(Self, ClipInfo), String> {
        let (ffmpeg, _) =
            hw::ffmpeg_tools().ok_or_else(|| "ffmpeg is not installed".to_string())?;
        let probe = probe_until(path, stop, slot.as_ref())?;
        if stop.is_some_and(|stop| stop.load(Ordering::Relaxed)) {
            return Err("stopped".into());
        }
        if probe.width < 2 || probe.height < 2 {
            return Err("clip has no picture".into());
        }
        let width = (probe.width as usize) & !1;
        let height = (probe.height as usize) & !1;
        let mut cmd = Command::new(ffmpeg);
        cmd.args([
            "-nostdin",
            "-hide_banner",
            "-loglevel",
            "error",
            "-stream_loop",
            "-1",
        ]);
        // Every thread of ffmpeg's holds pictures of its own.
        // The GPU is only asked about when it is wanted.
        let device = if vaapi { hw::vaapi().device.as_ref() } else { None };
        let threads = if device.is_some() { 1 } else { software_threads(&probe) };
        cmd.args(["-threads", &threads.to_string()]);
        if let Some(dev) = device {
            cmd.args(["-hwaccel", "vaapi", "-hwaccel_device"]).arg(dev);
            cmd.args(["-hwaccel_output_format", "vaapi"]);
        }
        cmd.arg("-i").arg(ffmpeg_input(path));
        cmd.args(["-an", "-sn", "-dn", "-map", "0:V:0"]);
        // Frames that can be shown as they are come straight through.
        let (filters, format) = match (device.is_some(), probe.plain.is_some()) {
            (true, true) => (format!("hwdownload,format={PAIRED_FMT}"), PAIRED_FMT),
            (true, false) => (vaapi_filters(width, height, probe.rotation), PIX_FMT),
            (false, true) => (format!("format={PIX_FMT}"), PIX_FMT),
            (false, false) => (format!("scale={width}:{height}:out_color_matrix=bt709,format={PIX_FMT}"), PIX_FMT),
        };
        cmd.args(["-vf", &filters]);
        // Writing pictures out needs no threads and no queue either.
        cmd.args(["-threads", "1", "-thread_queue_size", "1"]);
        cmd.args(["-f", "rawvideo", "-pix_fmt", format, "pipe:1"]);
        for (name, value) in HELPER_MALLOC {
            cmd.env(name, value);
        }
        // Stderr is discarded: a piped stderr nobody reads fills and stalls decode.
        cmd.stdin(Stdio::null())
            .stdout(Stdio::piped())
            .stderr(Stdio::null());
        let parent = std::process::id();
        // SAFETY: prctl/procctl and getppid are async-signal-safe and allocate
        // nothing; they run in the forked child before exec. A crashed shell
        // must not leave a looping ffmpeg behind.
        unsafe {
            cmd.pre_exec(move || parent_death(parent));
        }
        let child = cmd.spawn().map_err(|e| format!("ffmpeg: {e}"))?;
        let fps = if probe.fps > 1.0 { probe.fps } else { 30.0 };
        let mut decode = Self {
            child,
            width,
            height,
            step: Duration::from_secs_f32(1.0 / fps),
            pts: Duration::ZERO,
            filling: None,
            paired: format == PAIRED_FMT,
            matrix: probe.plain.unwrap_or(Matrix::Bt709),
            watch: None,
        };
        if let Some(slot) = slot {
            decode.watch(slot);
        }
        Ok((decode, probe.info()))
    }

    /// Waits for ffmpeg after its stdout closed. A looping decode must
    /// not end on its own: a clean exit with no more frames is still a
    /// failure, so the caller can fall back to software decode.
    pub fn finish(&mut self) -> Result<(), String> {
        // Hold the watch lock across the reap and clear the PID before
        // unlocking, so a stream drop cannot SIGKILL a reused PID.
        let watch = self.watch.clone();
        let mut guard = watch.as_ref().and_then(|slot| slot.lock().ok());
        let status = self.child.wait().map_err(|e| format!("ffmpeg: {e}"))?;
        if let Some(held) = guard.as_mut() {
            **held = None;
        }
        if status.success() {
            Err("ffmpeg ended the clip".into())
        } else {
            Err(format!("ffmpeg exited {status}"))
        }
    }

    /// Lets a stream drop kill this child while a read is blocked.
    pub fn watch(&mut self, slot: std::sync::Arc<std::sync::Mutex<Option<u32>>>) {
        if let Ok(mut held) = slot.lock() {
            *held = Some(self.child.id());
        }
        self.watch = Some(slot);
    }

    /// One picture, or `None` if none arrives before `deadline`.
    pub fn picture_before(&mut self, deadline: Instant) -> bool {
        self.picture_until(deadline, None)
    }

    /// [`Self::picture_before`], and stops early when `stop` is set.
    pub fn picture_until(&mut self, deadline: Instant, stop: Option<&AtomicBool>) -> bool {
        use std::io::Read as _;
        use std::os::fd::AsRawFd as _;
        let planes = self.filling.get_or_insert_with(|| Planes::new(self.width, self.height, self.paired));
        let Some(stdout) = self.child.stdout.as_mut() else {
            return false;
        };
        let fd = stdout.as_raw_fd();
        let flags = unsafe { libc::fcntl(fd, libc::F_GETFL) };
        if flags < 0 || unsafe { libc::fcntl(fd, libc::F_SETFL, flags | libc::O_NONBLOCK) } < 0 {
            return false;
        }
        while !planes.is_full() {
            if stop.is_some_and(|stop| stop.load(Ordering::Relaxed)) {
                return false;
            }
            let left = deadline.saturating_duration_since(Instant::now());
            if left.is_zero() {
                return false;
            }
            let mut pfd = libc::pollfd {
                fd,
                events: libc::POLLIN,
                revents: 0,
            };
            let wait = left.as_millis().min(i32::MAX as u128) as i32;
            let ready = unsafe { libc::poll(&mut pfd, 1, wait.max(1)) };
            if ready <= 0 {
                return false;
            }
            match stdout.read(planes.room()) {
                Ok(0) => return false,
                Ok(n) => planes.read(n),
                Err(e) if e.kind() == std::io::ErrorKind::WouldBlock || e.kind() == std::io::ErrorKind::Interrupted => {}
                Err(_) => return false,
            }
        }
        true
    }

    /// Next picture, or `None` at end / error.
    pub fn next_picture(&mut self, stop: &AtomicBool) -> Result<Option<Picture>, String> {
        if stop.load(Ordering::Relaxed) {
            return Ok(None);
        }
        let stdout = self
            .child
            .stdout
            .as_mut()
            .ok_or_else(|| "ffmpeg stdout closed".to_string())?;
        let planes = self.filling.get_or_insert_with(|| Planes::new(self.width, self.height, self.paired));
        if !read_picture(stdout, planes, stop)? {
            return Ok(None);
        }
        let pts = self.pts;
        self.pts += self.step;
        Ok(self.take_picture(pts))
    }

    /// The picture just read, if it is complete.
    fn take_picture(&mut self, pts: Duration) -> Option<Picture> {
        Picture::from_planes(self.filling.take()?, pts, self.matrix)
    }
}

impl Drop for Decode {
    fn drop(&mut self) {
        // Hold the watch lock across kill and wait so a stream drop cannot
        // SIGKILL a PID that has already been reaped and reused.
        let watch = self.watch.clone();
        let _guard = watch.as_ref().and_then(|slot| slot.lock().ok());
        let _ = self.child.kill();
        let _ = self.child.wait();
        if let Some(mut held) = _guard {
            *held = None;
        }
    }
}

/// Asks the kernel to kill this ffmpeg if the shell dies. Linux uses
/// `PR_SET_PDEATHSIG`; FreeBSD uses `procctl`. Then checks the parent is
/// still the process that spawned us, so a death between fork and exec
/// cannot leave the decoder running.
fn parent_death(parent: u32) -> std::io::Result<()> {
    #[cfg(target_os = "linux")]
    if unsafe { libc::prctl(libc::PR_SET_PDEATHSIG, libc::SIGKILL) } == -1 {
        return Err(std::io::Error::last_os_error());
    }
    #[cfg(target_os = "freebsd")]
    {
        let mut signal = libc::SIGKILL;
        if unsafe {
            libc::procctl(
                libc::P_PID,
                0,
                libc::PROC_PDEATHSIG_CTL,
                (&raw mut signal).cast(),
            )
        } == -1
        {
            return Err(std::io::Error::last_os_error());
        }
    }
    if unsafe { libc::getppid() } as u32 != parent {
        return Err(std::io::Error::from_raw_os_error(libc::ESRCH));
    }
    Ok(())
}

fn read_picture(r: &mut impl Read, planes: &mut Planes, stop: &AtomicBool) -> Result<bool, String> {
    while !planes.is_full() {
        if stop.load(Ordering::Relaxed) {
            return Ok(false);
        }
        match r.read(planes.room()) {
            Ok(0) => return Ok(false),
            Ok(n) => planes.read(n),
            Err(e) if e.kind() == std::io::ErrorKind::Interrupted => {}
            Err(e) => return Err(format!("ffmpeg: {e}")),
        }
    }
    Ok(true)
}

fn short(bytes: &[u8]) -> String {
    let s = String::from_utf8_lossy(&bytes[..bytes.len().min(MAX_PROBE)]);
    s.lines()
        .next()
        .unwrap_or("ffprobe failed")
        .trim()
        .to_string()
}

/// First frame of `path` as RGBA, through ffmpeg (any codec it can read).
pub fn first_rgba(path: &Path) -> Result<image::RgbaImage, String> {
    let (mut decode, _) = Decode::spawn(path, false)?;
    if !decode.picture_before(Instant::now() + PROBE_TIMEOUT) {
        return Err(format!(
            "{}: no frame before the decode timeout",
            path.display()
        ));
    }
    let pic = decode.take_picture(Duration::ZERO).ok_or_else(|| format!("{}: no frame", path.display()))?;
    pic.to_rgba_image()
        .ok_or_else(|| format!("{}: empty frame", path.display()))
}

/// Whether ffmpeg can open `path` as video.
pub fn can_decode(path: &Path) -> bool {
    probe(path).is_ok()
}

/// Whether a converted copy should be deleted. A missing ffprobe, or a
/// probe that timed out, is not proof the copy is damaged: playback may
/// still be using it.
pub fn copy_is_damaged(path: &Path) -> bool {
    match probe(path) {
        Ok(_) => false,
        Err(err) => copy_probe_failed(&err),
    }
}

fn copy_probe_failed(err: &str) -> bool {
    !err.contains("timed out")
        && !err.contains("not installed")
        && !err.starts_with("ffprobe could not run:")
}

/// Absolute path so a name with a colon is a file, not an ffmpeg protocol.
fn ffmpeg_input(path: &Path) -> std::path::PathBuf {
    std::path::absolute(path).unwrap_or_else(|_| path.to_path_buf())
}

/// Whether ffmpeg can actually decode a picture, not only read a header.
/// A copy cut short after its header still probes, then fails here.
/// A stalled decode is killed at [`PROBE_TIMEOUT`].
pub fn decodes_one(path: &Path) -> bool {
    decodes_one_until(path, None, None)
}

/// [`decodes_one`] that a covered desktop can stop. The probe child is
/// published on `watch` so dropping the stream kills it, and `stop` ends
/// the wait before the timeout.
pub fn decodes_one_until(
    path: &Path,
    stop: Option<&AtomicBool>,
    watch: Option<std::sync::Arc<std::sync::Mutex<Option<u32>>>>,
) -> bool {
    if stop.is_some_and(|stop| stop.load(Ordering::Relaxed)) {
        return false;
    }
    let spawned = match (watch, stop) {
        (Some(watch), Some(stop)) => Decode::spawn_watched_until(path, false, watch, stop),
        (Some(watch), None) => Decode::spawn_watched(path, false, watch),
        (None, _) => Decode::spawn(path, false),
    };
    let Ok((mut decode, _)) = spawned else {
        return false;
    };
    if stop.is_some_and(|stop| stop.load(Ordering::Relaxed)) {
        return false;
    }
    decode.picture_until(Instant::now() + PROBE_TIMEOUT, stop)
}

/// The converted copy's container for `codec`.
pub fn converted_extension(codec: Codec) -> &'static str {
    match codec {
        Codec::H264 => "mp4",
        Codec::Av1 | Codec::Vp9 => "webm",
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_stopped_probe_returns_before_ffprobe_runs() {
        let stop = AtomicBool::new(true);
        let started = Instant::now();
        let err = probe_until(Path::new("/no/such/clip.mp4"), Some(&stop), None).unwrap_err();
        assert!(err.contains("stopped"), "{err}");
        assert!(started.elapsed() < Duration::from_secs(1));
    }

    #[test]
    fn a_hung_command_stops_at_the_timeout() {
        let mut cmd = Command::new("sleep");
        cmd.arg("30");
        let started = Instant::now();
        let err = command_output(&mut cmd, Duration::from_millis(200)).unwrap_err();
        assert!(err.contains("timed out"), "{err}");
        assert!(started.elapsed() < Duration::from_secs(2));
    }

    /// Runs only as the process of its own of the next test.
    #[test]
    fn probing_entry() {
        let Some(note) = std::env::var_os("MANDARA_TEST_PROBING") else { return };
        let mut cmd = Command::new(std::env::current_exe().unwrap());
        cmd.args(["--exact", "ffmpeg::tests::probed_entry"]).env("MANDARA_TEST_PROBED", note);
        let _ = command_output(&mut cmd, Duration::from_secs(600));
    }

    /// Stands in for an ffprobe that takes its time: says which process it
    /// is, then waits. Runs only as [`probing_entry`]'s child.
    #[test]
    fn probed_entry() {
        let Some(note) = std::env::var_os("MANDARA_TEST_PROBED") else { return };
        std::fs::write(note, std::process::id().to_string()).unwrap();
        std::thread::sleep(Duration::from_secs(600));
    }

    /// The process that asks ffprobe may be killed at any moment.
    #[test]
    fn a_probe_ends_with_the_process_that_asked() {
        let note = std::env::temp_dir().join(format!("mandara-probing-{}", std::process::id()));
        let mut asks = Command::new(std::env::current_exe().unwrap())
            .args(["--exact", "ffmpeg::tests::probing_entry", "--nocapture"])
            .env("MANDARA_TEST_PROBING", &note)
            .stdout(Stdio::null())
            .spawn()
            .unwrap();
        let until = |what: &dyn Fn() -> bool| {
            let end = Instant::now() + Duration::from_secs(20);
            while !what() && Instant::now() < end {
                std::thread::sleep(Duration::from_millis(5));
            }
            what()
        };
        let pid = || std::fs::read_to_string(&note).ok()?.trim().parse::<u32>().ok();
        let started = until(&|| pid().is_some());
        let probe = pid();
        // `None`: nobody could tell. Not every system has a /proc as Linux
        // has it, and a `ps` that found nothing says nothing at all.
        let runs = || {
            let pid = probe?.to_string();
            let state = if cfg!(target_os = "linux") {
                match std::fs::read_to_string(format!("/proc/{pid}/stat")) {
                    Ok(stat) => stat.rsplit_once(") ")?.1.to_owned(),
                    Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Some(false),
                    Err(_) => return None,
                }
            } else {
                let ps = Command::new("ps").args(["-o", "stat=", "-p", &pid]).output().ok()?;
                if ps.status.code() == Some(1) && ps.stdout.is_empty() && ps.stderr.is_empty() {
                    return Some(false);
                }
                String::from_utf8(ps.stdout).ok().filter(|_| ps.status.success())?.trim().to_owned()
            };
            state.chars().next().map(|s| s != 'Z')
        };
        let ran = runs();
        asks.kill().unwrap();
        asks.wait().unwrap();
        let _ = std::fs::remove_file(&note);
        assert!(started && ran == Some(true));
        assert!(until(&|| runs() == Some(false)), "it was left behind");
    }

    #[test]
    fn a_finished_command_returns_its_output() {
        let mut cmd = Command::new("printf");
        cmd.arg("ok");
        let out = command_output(&mut cmd, PROBE_TIMEOUT).unwrap();
        assert!(out.status.success());
        assert_eq!(out.stdout, b"ok");
    }

    #[test]
    fn probe_line_reads_h264() {
        let p = parse_probe("codec_name=h264\nwidth=1280\nheight=720\npix_fmt=yuv420p\ncolor_range=tv\ncolor_space=bt709\navg_frame_rate=30/1\nduration=24.0\n").unwrap();
        assert_eq!(p.duration, Some(Duration::from_secs(24)));
        assert_eq!(p.plain, Some(Matrix::Bt709));
        assert_eq!(p.codec, Some(Codec::H264));
        assert_eq!((p.width, p.height), (1280, 720));
        assert!((p.fps - 30.0).abs() < 0.01);
    }

    #[test]
    fn a_quarter_turn_swaps_the_probed_size() {
        assert_eq!(display_size(1920, 1080, 90), (1080, 1920));
        assert_eq!(display_size(1920, 1080, -90), (1080, 1920));
        assert_eq!(display_size(1920, 1080, 180), (1920, 1080));
        let turned = parse_probe("codec_name=h264\nwidth=1920\nheight=1080\npix_fmt=yuv420p\ncolor_range=tv\ncolor_space=bt709\navg_frame_rate=30/1\nduration=4.0\nrotation=-90\n").unwrap();
        assert_eq!(turned.plain, None, "ffmpeg turns it");
        assert_eq!((turned.width, turned.height), (1080, 1920));
        assert_eq!(turned.rotation, -90);
        assert_eq!(
            vaapi_filters(1080, 1920, 90),
            "hwdownload,format=nv12,format=yuv420p,transpose=cclock,scale=1080:1920:out_color_matrix=bt709"
        );
        assert_eq!(
            vaapi_filters(1080, 1920, -90),
            "hwdownload,format=nv12,format=yuv420p,transpose=clock,scale=1080:1920:out_color_matrix=bt709"
        );
        assert_eq!(
            vaapi_filters(1920, 1080, 180),
            "hwdownload,format=nv12,format=yuv420p,hflip,vflip,scale=1920:1080:out_color_matrix=bt709"
        );
        assert_eq!(
            vaapi_filters(1920, 1080, 0),
            "hwdownload,format=nv12,format=yuv420p,scale=1920:1080:out_color_matrix=bt709"
        );
    }

    /// Only frames that need nothing done to them skip ffmpeg's filters.
    #[test]
    fn plain_frames_are_told_from_the_rest() {
        let plain = |w: u32, pix: &str, range: &str, space: &str| {
            parse_probe(&format!("codec_name=av1\nwidth={w}\nheight=1080\npix_fmt={pix}\ncolor_range={range}\ncolor_space={space}\navg_frame_rate=30/1\nduration=N/A\n")).unwrap().plain
        };
        assert_eq!(plain(1920, "yuv420p", "tv", "bt709"), Some(Matrix::Bt709));
        assert_eq!(plain(1920, "yuv420p", "unknown", "smpte170m"), Some(Matrix::Bt601));
        assert_eq!(plain(1920, "yuv420p", "tv", "unknown"), Some(Matrix::Bt601));
        for (w, pix, range, space) in [(1921, "yuv420p", "tv", "bt709"), (1920, "yuv420p10le", "tv", "bt709"), (1920, "yuv420p", "pc", "bt709"), (1920, "yuv420p", "tv", "bt2020nc")] {
            assert_eq!(plain(w, pix, range, space), None, "{w} {pix} {range} {space}");
        }
    }

    #[test]
    fn a_clip_is_probed_once_until_it_changes() {
        let Some((ffmpeg, _)) = hw::ffmpeg_tools() else {
            return;
        };
        let dir = tempfile::tempdir().unwrap();
        let clip = dir.path().join("clip.mkv");
        let make = |size: &str| {
            Command::new(&ffmpeg)
                .args(["-nostdin", "-v", "error", "-y", "-f", "lavfi", "-i", &format!("color=s={size}:d=0.2"), "-c:v", "ffv1"])
                .arg(&clip)
                .status()
                .is_ok_and(|s| s.success())
        };
        if !make("64x48") {
            return;
        }
        assert_eq!(probe(&clip).unwrap().width, 64);
        let kept = |path: &Path| PROBED.lock().unwrap().iter().filter(|(s, _)| s.path == path).count();
        assert_eq!(kept(&clip), 1);
        assert!(make("128x48"));
        assert_eq!(probe(&clip).unwrap().width, 128, "an edited clip is asked about again");
        assert_eq!(kept(&clip), 1);
        std::fs::write(&clip, b"cut short").unwrap();
        assert!(probe(&clip).is_err());
        assert!(probe(&dir.path().join("none.mkv")).is_err());
    }

    /// A clip swapped for one of the same length and time is another clip.
    #[test]
    fn a_replaced_clip_has_another_stamp() {
        let dir = tempfile::tempdir().unwrap();
        let (clip, other) = (dir.path().join("clip.mp4"), dir.path().join("other.mp4"));
        std::fs::write(&clip, b"one").unwrap();
        std::fs::write(&other, b"two").unwrap();
        let before = Stamp::of(&clip).unwrap();
        assert!(Stamp::of(&clip).as_ref() == Some(&before));
        std::fs::File::options().write(true).open(&other).unwrap().set_modified(before.modified.unwrap()).unwrap();
        std::fs::rename(&other, &clip).unwrap();
        let after = Stamp::of(&clip).unwrap();
        assert_eq!((after.len, after.modified), (before.len, before.modified));
        assert!(after != before);
    }

    /// Every way a clip can come out of ffmpeg shows the colours the filter
    /// chain gives.
    #[test]
    fn plain_frames_show_the_same_colours() {
        let Some((ffmpeg, _)) = hw::ffmpeg_tools() else {
            return;
        };
        let dir = tempfile::tempdir().unwrap();
        for (space, name) in [("bt709", "a"), ("smpte170m", "b")] {
            let clip = dir.path().join(format!("{name}.mp4"));
            let made = Command::new(&ffmpeg)
                .args(["-nostdin", "-v", "error", "-f", "lavfi", "-i", "testsrc2=size=320x240:rate=10:duration=0.3", "-vf"])
                .arg(format!("scale=out_color_matrix={space}:out_range=tv,format=yuv420p,setparams=colorspace={space}:range=tv"))
                .args(["-c:v", "libx264", "-crf", "10", "-colorspace", space])
                .arg(&clip)
                .status();
            if !made.is_ok_and(|s| s.success()) {
                return;
            }
            assert!(probe(&clip).unwrap().plain.is_some(), "{space}");
            let raw = Command::new(&ffmpeg).args(["-nostdin", "-v", "error", "-i"]).arg(&clip).args(["-frames:v", "1", "-vf", "scale=320:240:out_color_matrix=bt709,format=yuv420p", "-f", "rawvideo", "pipe:1"]).output().unwrap().stdout;
            let want = Picture::from_yuv420(320, 240, Duration::ZERO, raw).unwrap().to_rgba_image().unwrap();
            for vaapi in [false, true] {
                if vaapi && !(hw::vaapi().device.is_some() && hw::vaapi().h264) {
                    continue;
                }
                let (mut decode, _) = Decode::spawn(&clip, vaapi).unwrap_or_else(|e| panic!("{space} vaapi {vaapi}: {e}"));
                let got = decode.next_picture(&AtomicBool::new(false)).unwrap().unwrap_or_else(|| panic!("{space} vaapi {vaapi}: no picture"));
                let got = got.to_rgba_image().unwrap();
                let off: u64 = got.as_raw().iter().zip(want.as_raw()).map(|(a, b)| u64::from(a.abs_diff(*b))).sum();
                // The filter resamples the colours of the other kind, which
                // blurs their edges a little.
                let mean = off as f64 / got.as_raw().len() as f64;
                assert!(mean <= if space == "bt709" { 0.0 } else { 3.0 }, "{space} vaapi {vaapi}: {mean}");
            }
        }
    }

    #[test]
    fn vaapi_decode_matches_software_autorotate() {
        let Some((ffmpeg, _)) = hw::ffmpeg_tools() else {
            return;
        };
        if hw::vaapi().device.is_none() {
            return;
        }
        let dir = tempfile::tempdir().unwrap();
        let source = dir.path().join("src.mp4");
        let turned = dir.path().join("turned.mp4");
        let made = Command::new(&ffmpeg)
            .args([
                "-nostdin",
                "-hide_banner",
                "-loglevel",
                "error",
                "-f",
                "lavfi",
                "-i",
                "testsrc=size=128x64:rate=10:duration=0.3",
                "-c:v",
                "libx264",
                "-pix_fmt",
                "yuv420p",
                "-an",
            ])
            .arg(&source)
            .status();
        if !made.is_ok_and(|s| s.success()) {
            return;
        }
        let tagged = Command::new(&ffmpeg)
            .args([
                "-nostdin",
                "-hide_banner",
                "-loglevel",
                "error",
                "-display_rotation",
                "90",
                "-i",
            ])
            .arg(&source)
            .args(["-c", "copy"])
            .arg(&turned)
            .status();
        if !tagged.is_ok_and(|s| s.success()) || !turned.is_file() {
            return;
        }
        let stop = AtomicBool::new(false);
        let (mut software, _) = Decode::spawn(&turned, false).expect("software decode");
        let (mut hardware, info) = Decode::spawn(&turned, true).expect("VA-API decode");
        assert_eq!((info.width, info.height), (64, 128));
        let soft = software.next_picture(&stop).unwrap().expect("software frame");
        let hard = hardware.next_picture(&stop).unwrap().expect("VA-API frame");
        assert_eq!((hard.width(), hard.height()), (64, 128));
        let soft_px = soft.to_rgba_image().expect("software pixels");
        let hard_px = hard.to_rgba_image().expect("VA-API pixels");
        assert_eq!(soft_px.as_raw(), hard_px.as_raw(), "VA-API must autorotate like software");
    }

    #[test]
    fn yuv420_picture_round_trips_size() {
        let w = 4;
        let h = 2;
        let yuv = vec![16u8; w * h * 3 / 2];
        let pic = Picture::from_yuv420(w, h, Duration::ZERO, yuv).unwrap();
        assert_eq!((pic.width(), pic.height()), (w, h));
        assert!(pic.to_rgba_image().is_some());
    }

    #[test]
    fn a_timeout_or_missing_probe_does_not_condemn_a_copy() {
        assert!(!copy_probe_failed("ffprobe: timed out"));
        assert!(!copy_probe_failed("ffmpeg is not installed"));
        assert!(!copy_probe_failed("ffprobe could not run: Permission denied"));
        assert!(copy_probe_failed("ffprobe: Invalid data found"));
    }

    #[test]
    fn probe_and_decode_skip_an_attached_picture() {
        let Some((ffmpeg, _)) = hw::ffmpeg_tools() else {
            return;
        };
        let dir = tempfile::tempdir().unwrap();
        let movie = dir.path().join("movie.mp4");
        let cover = dir.path().join("cover.jpg");
        let tagged = dir.path().join("tagged.mp4");
        let made = Command::new(&ffmpeg)
            .args([
                "-nostdin",
                "-hide_banner",
                "-loglevel",
                "error",
                "-f",
                "lavfi",
                "-i",
                "color=c=black:s=64x48:d=0.2",
                "-c:v",
                "libx264",
                "-pix_fmt",
                "yuv420p",
                "-an",
            ])
            .arg(&movie)
            .status();
        let art = Command::new(&ffmpeg)
            .args([
                "-nostdin",
                "-hide_banner",
                "-loglevel",
                "error",
                "-f",
                "lavfi",
                "-i",
                "color=c=red:s=16x16",
                "-frames:v",
                "1",
            ])
            .arg(&cover)
            .status();
        if !made.is_ok_and(|s| s.success()) || !art.is_ok_and(|s| s.success()) {
            return;
        }
        let muxed = Command::new(&ffmpeg)
            .args(["-nostdin", "-hide_banner", "-loglevel", "error", "-i"])
            .arg(&movie)
            .arg("-i")
            .arg(&cover)
            .args([
                "-map",
                "0",
                "-map",
                "1",
                "-c",
                "copy",
                "-disposition:v:1",
                "attached_pic",
            ])
            .arg(&tagged)
            .status();
        if !muxed.is_ok_and(|s| s.success()) || !tagged.is_file() {
            return;
        }
        let probe = probe(&tagged).expect("the movie probes");
        assert_eq!((probe.width, probe.height), (64, 48));
        let (mut decode, info) = Decode::spawn(&tagged, false).expect("the movie decodes");
        assert_eq!((info.width, info.height), (64, 48));
        let stop = AtomicBool::new(false);
        let pic = decode.next_picture(&stop).unwrap().expect("a frame");
        assert_eq!((pic.width(), pic.height()), (64, 48));
    }
}
