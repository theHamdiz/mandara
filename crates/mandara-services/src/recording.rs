//! Screen recording, pure Rust end to end: frames come from a persistent
//! `zwlr_screencopy_v1` session (whole output or a region), are converted
//! to BT.709 YUV 4:2:0, encoded to AV1 with rav1e, and muxed into WebM by
//! the shared sink in `mandara-av1`. Timestamps are the real capture times, so the
//! file stays in sync even when frames are dropped under load.

use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, Condvar, Mutex};
use std::time::{Duration, Instant};

use mandara_i18n::t;

use crate::screencopy::FrameSource;

/// The shared AV1 + WebM sink (also used by the wallpaper generator).
pub use mandara_av1::{MAX_FPS, MIN_FPS, RECORD_MIN_QUANTIZER, RECORD_QUANTIZER, SinkOptions, VideoSink, WebmWriter, rgb16_to_yuv420_10, to_yuv420};

pub mod backend;
pub mod external;
pub mod history;
pub mod plan;
pub mod session;

/// The encoder thread must report ready within this (failure detection).
const READY_TIMEOUT: Duration = Duration::from_secs(5);
/// Frame queue wait so the encoder loop notices a stop request promptly.
const FRAME_WAIT: Duration = Duration::from_millis(100);

#[derive(Clone, Debug, PartialEq)]
pub struct RecordOptions {
    /// Output name (xdg-output), empty for the first output.
    pub output: String,
    /// Logical region relative to the output (`x, y, w, h`), or the whole output.
    pub region: Option<(i32, i32, i32, i32)>,
    pub fps: u32,
    /// Encoded frames are scaled down to fit within this width and height
    /// (never up).
    pub max_width: u32,
    pub max_height: u32,
    /// Base quantizer, 0–255 (lower is better quality and a larger file).
    pub quantizer: u8,
    pub path: PathBuf,
}

impl RecordOptions {
    /// Whole-output (or region) recording at the default quality, no
    /// height limit.
    pub fn new(output: String, region: Option<(i32, i32, i32, i32)>, fps: u32, max_width: u32, path: PathBuf) -> Self {
        RecordOptions { output, region, fps, max_width, max_height: u32::MAX, quantizer: RECORD_QUANTIZER, path }
    }
}

/// The capture thread waits here while a recording is paused.
#[derive(Default)]
struct Gate {
    paused: Mutex<bool>,
    wake: Condvar,
}

impl Gate {
    fn set(&self, paused: bool) {
        if let Ok(mut p) = self.paused.lock() {
            *p = paused;
        }
        self.wake.notify_all();
    }

    /// Blocks while paused (until resumed or `stop`); returns how long.
    fn wait(&self, stop: &AtomicBool) -> Duration {
        let Ok(mut p) = self.paused.lock() else { return Duration::ZERO };
        if !*p {
            return Duration::ZERO;
        }
        let since = Instant::now();
        while *p && !stop.load(Ordering::SeqCst) {
            p = match self.wake.wait(p) {
                Ok(p) => p,
                Err(_) => break,
            };
        }
        since.elapsed()
    }
}

#[derive(Clone, Debug, PartialEq)]
pub struct RecordingResult {
    pub path: PathBuf,
    pub duration: Duration,
    pub frames: u64,
    pub dropped: u64,
    pub width: u32,
    pub height: u32,
    pub bytes: u64,
}

/// A running recording; [`Recording::stop`] finishes and returns the file.
pub struct Recording {
    stop: Arc<AtomicBool>,
    gate: Arc<Gate>,
    frames: Arc<AtomicU64>,
    thread: Option<std::thread::JoinHandle<Result<RecordingResult, String>>>,
    /// Closes when the recording thread ends (stopped or failed).
    pub ended: async_channel::Receiver<()>,
    pub started: Instant,
    pub path: PathBuf,
}

impl Recording {
    pub fn frames(&self) -> u64 {
        self.frames.load(Ordering::Relaxed)
    }

    pub fn is_running(&self) -> bool {
        self.thread.as_ref().is_some_and(|t| !t.is_finished())
    }

    /// Pauses or resumes capturing; paused time is left out of the file.
    pub fn set_paused(&self, paused: bool) {
        self.gate.set(paused);
    }

    /// Stops capturing, flushes the encoder and finalizes the file.
    pub fn stop(mut self) -> Result<RecordingResult, String> {
        self.stop.store(true, Ordering::SeqCst);
        self.gate.set(false);
        match self.thread.take() {
            Some(thread) => thread.join().map_err(|_| t("The recording thread crashed").to_string())?,
            None => Err(t("The recording already finished").into()),
        }
    }
}

impl Drop for Recording {
    fn drop(&mut self) {
        self.stop.store(true, Ordering::SeqCst);
        self.gate.set(false);
    }
}

/// One frame ready for the encoder.
struct Yuv {
    y: Vec<u8>,
    u: Vec<u8>,
    v: Vec<u8>,
    at: Duration,
}

/// Even dimensions no wider than `max_w`, keeping the aspect ratio.
pub fn encode_size(w: u32, h: u32, max_w: u32) -> (u32, u32) {
    encode_size_within(w, h, max_w, u32::MAX)
}

/// Even dimensions within `max_w × max_h` (never larger than `w × h`),
/// keeping the aspect ratio.
pub fn encode_size_within(w: u32, h: u32, max_w: u32, max_h: u32) -> (u32, u32) {
    let (w64, h64) = (u64::from(w.max(1)), u64::from(h.max(1)));
    let (mut w2, mut h2) = (w64, h64);
    if w2 > u64::from(max_w) {
        (w2, h2) = (u64::from(max_w), h64 * u64::from(max_w) / w64);
    }
    if h2 > u64::from(max_h) {
        (w2, h2) = (w64 * u64::from(max_h) / h64, u64::from(max_h));
    }
    let even = |v: u64| (u32::try_from(v).unwrap_or(u32::MAX) & !1).max(2);
    (even(w2), even(h2))
}

/// Starts recording on two threads (capture → encode).
pub fn start(opts: RecordOptions) -> Result<Recording, String> {
    let stop = Arc::new(AtomicBool::new(false));
    let gate = Arc::new(Gate::default());
    let frames = Arc::new(AtomicU64::new(0));
    let (ready_tx, ready_rx) = std::sync::mpsc::channel::<Result<(), String>>();
    let (ended_tx, ended) = async_channel::bounded::<()>(1);
    let (stop2, gate2, frames2, path) = (stop.clone(), gate.clone(), frames.clone(), opts.path.clone());
    let thread = std::thread::Builder::new()
        .name("mandara-record".into())
        .spawn(move || {
            let result = run(opts, stop2, gate2, frames2, ready_tx);
            // Dropping the sender tells the shell the recording ended.
            drop(ended_tx);
            result
        })
        .map_err(|e| e.to_string())?;
    // Surface setup errors (no screencopy, bad region…) to the caller.
    match ready_rx.recv_timeout(READY_TIMEOUT) {
        Ok(Ok(())) => Ok(Recording { stop, gate, frames, thread: Some(thread), ended, started: Instant::now(), path }),
        Ok(Err(err)) => {
            let _ = thread.join();
            Err(err)
        }
        Err(_) => Err(t("The recording did not start in time").into()),
    }
}

fn run(opts: RecordOptions, stop: Arc<AtomicBool>, gate: Arc<Gate>, frames: Arc<AtomicU64>, ready: std::sync::mpsc::Sender<Result<(), String>>) -> Result<RecordingResult, String> {
    let setup = (|| -> Result<_, String> {
        let mut source = FrameSource::new(&opts.output, opts.region).map_err(|e| format!("{e:#}"))?.with_cursor(true);
        let (w, h) = {
            let first = source.next_frame().map_err(|e| format!("{e:#}"))?;
            (first.width, first.height)
        };
        Ok((source, w, h))
    })();
    let (mut source, sw, sh) = match setup {
        Ok(v) => v,
        Err(e) => {
            let _ = ready.send(Err(e.clone()));
            return Err(e);
        }
    };
    let (dw, dh) = encode_size_within(sw, sh, opts.max_width, opts.max_height);
    let fps = opts.fps.clamp(MIN_FPS, MAX_FPS);
    let sink_opts = SinkOptions { quantizer: opts.quantizer, min_quantizer: opts.quantizer.min(RECORD_MIN_QUANTIZER), ..SinkOptions::new(dw, dh, fps) };
    let mut sink = match VideoSink::create(&opts.path, &sink_opts) {
        Ok(s) => s,
        Err(e) => {
            let _ = ready.send(Err(e.clone()));
            return Err(e);
        }
    };
    let _ = ready.send(Ok(()));

    // Capture thread: paced at `fps`, drops frames when the encoder lags.
    let (tx, rx) = std::sync::mpsc::sync_channel::<Yuv>(3);
    let dropped = Arc::new(AtomicU64::new(0));
    let (cap_stop, cap_dropped) = (stop.clone(), dropped.clone());
    let capture = std::thread::Builder::new().name("mandara-record-capture".into()).spawn(move || {
        let t0 = Instant::now();
        let interval = Duration::from_secs_f64(1.0 / fps as f64);
        let mut next = t0;
        // Time spent paused, left out of the timestamps.
        let mut paused = Duration::ZERO;
        while !cap_stop.load(Ordering::SeqCst) {
            let waited = gate.wait(&cap_stop);
            if !waited.is_zero() {
                paused += waited;
                next = Instant::now();
                continue;
            }
            let now = Instant::now();
            if now < next {
                std::thread::sleep(next - now);
            }
            next += interval;
            let Ok(f) = source.next_frame() else { break };
            let (y, u, v) = to_yuv420(f.data, f.width, f.height, f.stride, f.bgr, f.y_invert, dw, dh);
            match tx.try_send(Yuv { y, u, v, at: t0.elapsed().saturating_sub(paused) }) {
                Ok(()) => {}
                Err(std::sync::mpsc::TrySendError::Full(_)) => {
                    cap_dropped.fetch_add(1, Ordering::Relaxed);
                }
                Err(std::sync::mpsc::TrySendError::Disconnected(_)) => break,
            }
        }
    });

    loop {
        match rx.recv_timeout(FRAME_WAIT) {
            Ok(yuv) => {
                sink.push_yuv420(&yuv.y, &yuv.u, &yuv.v, yuv.at)?;
                frames.store(sink.frames(), Ordering::Relaxed);
            }
            Err(std::sync::mpsc::RecvTimeoutError::Timeout) => {}
            Err(std::sync::mpsc::RecvTimeoutError::Disconnected) => break,
        }
        if stop.load(Ordering::SeqCst) && capture.as_ref().is_ok_and(|c| c.is_finished()) {
            // Encode whatever the capture thread already queued.
            while let Ok(yuv) = rx.try_recv() {
                sink.push_yuv420(&yuv.y, &yuv.u, &yuv.v, yuv.at)?;
            }
            break;
        }
    }
    let duration = sink.last_at() + Duration::from_secs_f64(1.0 / fps as f64);
    let (frames_written, bytes) = sink.finish(duration)?;
    frames.store(frames_written, Ordering::Relaxed);
    Ok(RecordingResult { path: opts.path, duration, frames: frames_written, dropped: dropped.load(Ordering::Relaxed), width: dw, height: dh, bytes })
}

/// `~/Videos/Recordings/Recording_<time>.webm` (XDG videos dir).
pub fn default_path() -> PathBuf {
    let dir = dirs::video_dir().unwrap_or_else(|| dirs::home_dir().unwrap_or_default().join("Videos")).join("Recordings");
    crate::screenshot::unique_path(&dir, &format!("Recording_{}", chrono::Local::now().format("%Y-%m-%d_%H-%M-%S")), "webm")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn encode_size_is_even_and_bounded() {
        assert_eq!(encode_size(3840, 2160, 1920), (1920, 1080));
        assert_eq!(encode_size(801, 601, 1920), (800, 600));
        assert_eq!(encode_size(5000, 1, 1920), (1920, 2));
    }
}
