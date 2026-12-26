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
use super::av1::Picture;
use super::hw::{self, Codec};

/// Longest ffprobe listing kept.
const MAX_PROBE: usize = 8 * 1024;
/// Longest a metadata probe or a VA-API listing may run. A stuck ffprobe,
/// vainfo or ffmpeg must not freeze wallpaper playback.
pub(crate) const PROBE_TIMEOUT: Duration = Duration::from_secs(5);
/// How often a probe is checked while it runs.
const PROBE_POLL: Duration = Duration::from_millis(20);
/// ffmpeg is asked for 8-bit 4:2:0 so conversion stays on the existing path.
const PIX_FMT: &str = "yuv420p";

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
    let (_, ffprobe) = hw::ffmpeg_tools().ok_or_else(|| "ffmpeg is not installed".to_string())?;
    let mut cmd = Command::new(ffprobe);
    cmd.args([
        "-v",
        "error",
        "-select_streams",
        "V:0",
        "-show_entries",
        "stream=codec_name,width,height,avg_frame_rate,duration:stream_side_data=rotation:stream_tags=rotate",
        "-of",
        "csv=p=0",
    ])
    .arg(ffmpeg_input(path));
    let out = command_output_until(&mut cmd, PROBE_TIMEOUT, stop, watch)
        .map_err(|e| format!("ffprobe could not run: {e}"))?;
    if !out.status.success() {
        return Err(short(&out.stderr));
    }
    let text = String::from_utf8_lossy(&out.stdout);
    parse_probe_output(text.trim()).ok_or_else(|| format!("ffprobe: {}", text.trim()))
}

/// ffprobe csv, with an optional rotation on the same line or the next.
/// A quarter turn swaps the size ffmpeg's autorotate will decode.
pub fn parse_probe_output(text: &str) -> Option<Probe> {
    let mut lines = text.lines().map(str::trim).filter(|line| !line.is_empty());
    let first = lines.next()?;
    let mut probe = parse_probe_line(first)?;
    probe.rotation = rotation_in(first)
        .or_else(|| lines.find_map(rotation_in))
        .unwrap_or(0);
    (probe.width, probe.height) = display_size(probe.width, probe.height, probe.rotation);
    Some(probe)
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

fn rotation_in(line: &str) -> Option<i32> {
    let degrees = |part: &str| {
        let part = part.trim();
        if part.is_empty() || part.eq_ignore_ascii_case("N/A") {
            return None;
        }
        part.parse::<f32>().ok().map(|deg| deg.round() as i32)
    };
    degrees(line).or_else(|| line.split(',').skip(5).find_map(degrees))
}

pub use super::display_size;

/// `codec,width,height,fps,duration` from ffprobe csv.
pub fn parse_probe_line(line: &str) -> Option<Probe> {
    let mut parts = line.split(',');
    let codec_name = parts.next()?.trim().to_string();
    let width = parts.next()?.trim().parse().ok()?;
    let height = parts.next()?.trim().parse().ok()?;
    let fps = parse_rate(parts.next().unwrap_or("0/1"));
    let duration = parts
        .next()
        .and_then(|d| d.trim().parse::<f64>().ok())
        .filter(|d| *d > 0.0)
        .map(Duration::from_secs_f64);
    Some(Probe {
        codec: Codec::parse(&codec_name),
        codec_name,
        width,
        height,
        fps,
        duration,
        rotation: 0,
    })
}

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
    buf: Vec<u8>,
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
        if vaapi && let Some(dev) = hw::vaapi().device.as_ref() {
            cmd.args(["-hwaccel", "vaapi", "-hwaccel_device"]).arg(dev);
            cmd.args(["-hwaccel_output_format", "vaapi"]);
        }
        cmd.arg("-i").arg(ffmpeg_input(path));
        cmd.args(["-an", "-sn", "-dn", "-map", "0:V:0"]);
        if vaapi && hw::vaapi().device.is_some() {
            cmd.args(["-vf", &vaapi_filters(width, height, probe.rotation)]);
        } else {
            cmd.args(["-vf", &format!(
                "scale={width}:{height}:out_color_matrix=bt709,format={PIX_FMT}"
            )]);
        }
        cmd.args(["-f", "rawvideo", "-pix_fmt", PIX_FMT, "pipe:1"]);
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
            buf: vec![0; width * height * 3 / 2],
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
        let Some(stdout) = self.child.stdout.as_mut() else {
            return false;
        };
        let fd = stdout.as_raw_fd();
        let flags = unsafe { libc::fcntl(fd, libc::F_GETFL) };
        if flags < 0 || unsafe { libc::fcntl(fd, libc::F_SETFL, flags | libc::O_NONBLOCK) } < 0 {
            return false;
        }
        let mut filled = 0;
        while filled < self.buf.len() {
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
            match stdout.read(&mut self.buf[filled..]) {
                Ok(0) => return false,
                Ok(n) => filled += n,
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
        if !read_exact(stdout, &mut self.buf, stop)? {
            return Ok(None);
        }
        let pts = self.pts;
        self.pts += self.step;
        let yuv = std::mem::take(&mut self.buf);
        let picture = Picture::from_yuv420(self.width, self.height, pts, yuv)
            .ok_or_else(|| "ffmpeg frame size mismatch".to_string())?;
        self.buf = vec![0; self.width * self.height * 3 / 2];
        Ok(Some(picture))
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

fn read_exact(r: &mut impl Read, buf: &mut [u8], stop: &AtomicBool) -> Result<bool, String> {
    let mut filled = 0;
    while filled < buf.len() {
        if stop.load(Ordering::Relaxed) {
            return Ok(false);
        }
        match r.read(&mut buf[filled..]) {
            Ok(0) => return Ok(false),
            Ok(n) => filled += n,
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
    let probe = probe(path)?;
    let (mut decode, _) = Decode::spawn(path, false)?;
    if !decode.picture_before(Instant::now() + PROBE_TIMEOUT) {
        return Err(format!(
            "{}: no frame before the decode timeout",
            path.display()
        ));
    }
    let yuv = std::mem::take(&mut decode.buf);
    let pic = Picture::from_yuv420(decode.width, decode.height, Duration::ZERO, yuv)
        .ok_or_else(|| format!("{}: no frame", path.display()))?;
    let _ = probe;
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
        let p = parse_probe_line("h264,1280,720,30/1,24.0").unwrap();
        assert_eq!(p.codec, Some(Codec::H264));
        assert_eq!((p.width, p.height), (1280, 720));
        assert!((p.fps - 30.0).abs() < 0.01);
    }

    #[test]
    fn a_quarter_turn_swaps_the_probed_size() {
        assert_eq!(display_size(1920, 1080, 90), (1080, 1920));
        assert_eq!(display_size(1920, 1080, -90), (1080, 1920));
        assert_eq!(display_size(1920, 1080, 180), (1920, 1080));
        let turned = parse_probe_output("h264,1920,1080,30/1,4.0,-90").unwrap();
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
