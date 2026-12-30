//! Live audio spectrum of what's playing, for visualizers: records the
//! default output's monitor through the PulseAudio protocol (PipeWire's
//! pipewire-pulse speaks it too), runs a Hann-windowed FFT and folds it into
//! log-spaced bands smoothed for display. Pure Rust (`pulseaudio`,
//! `rustfft`).
//!
//! The analysis moves through the sound in even steps ([`HOP`]), however
//! large the blocks it comes in are, and [`Spectrum::bands`] reads the
//! levels between two steps (`timeline`): they move with every frame, at
//! any redraw rate.
//!
//! Capture runs only while at least one [`Spectrum`] handle is alive: the
//! first `subscribe()` starts it, dropping the last handle stops it.

use std::ffi::CString;
use std::io::{BufReader, Read};
use std::os::unix::net::UnixStream;
use std::sync::atomic::{AtomicBool, AtomicU64, AtomicUsize, Ordering};
use std::sync::{Arc, Mutex, OnceLock};
use std::time::{Duration, Instant};

mod timeline;

use pulseaudio::protocol::{self, Command};
use rustfft::FftPlanner;
use rustfft::num_complex::Complex;
use timeline::{STEP, Timeline};

/// Bumped when audio sinks or playback activity changes so an open capture
/// switches monitors (e.g. speakers → headphones or game routed off-default).
static SINK_EPOCH: AtomicU64 = AtomicU64::new(0);

/// Tells an active [`Spectrum`] capture thread to re-check which monitor source
/// is carrying live playback audio.
pub(crate) fn notify_sink_change() {
    SINK_EPOCH.fetch_add(1, Ordering::Relaxed);
}

/// Number of bands delivered.
pub const BANDS: usize = 32;
const RATE: u32 = 48_000;
const FFT: usize = 2048;
const LOW_HZ: f32 = 40.0;
const HIGH_HZ: f32 = 16_000.0;
/// Bytes per `Float32Le` mono sample.
const SAMPLE_BYTES: usize = 4;
/// Samples in one block asked of the server, ~43 ms. PipeWire runs the
/// whole sound graph, the music player and its effects included, at the
/// shortest step anyone in it asks for, and short steps crackle on a busy
/// machine. This is the longest step it takes by itself, so listening never
/// shortens anyone's; `timeline` moves the levels evenly between two blocks.
const BLOCK: u32 = 2048;
/// Socket read timeout: how often a quiet capture re-checks subscribers.
const READ_TIMEOUT: Duration = Duration::from_millis(500);
/// Samples between two analyses: one [`STEP`] of sound.
const HOP: usize = (RATE as u128 * STEP.as_millis() / 1000) as usize;
/// The most of one block that is analysed. Only a stalled server sends
/// more, and the levels of its older part are past.
const NEWEST_HOPS: usize = 6;
/// Most recent samples scanned for audible sound, and the peak counting as sound.
const PEAK_WINDOW: usize = 1024;
const AUDIBLE_PEAK: f32 = 0.003;
/// "Recently audible" window of [`Spectrum::is_active`].
const ACTIVE_WINDOW: Duration = Duration::from_secs(1);
/// Automatic gain: the ceiling's floor and its per-analysis decay.
const GAIN_FLOOR: f32 = 0.35;
const GAIN_DECAY: f32 = 0.9977;
/// Smoothing toward a louder (attack) or quieter (release) level, per
/// analysis.
const ATTACK: f32 = 0.5;
const RELEASE: f32 = 0.14;
/// Hann window: `0.5 − 0.5·cos(2πi/N)`.
const HANN_HALF: f32 = 0.5;
/// Folding: dB range mapped to 0..=1 (−70 … −10 dBFS) and the treble lift
/// added across the bands.
const DB_FLOOR: f32 = -70.0;
const DB_RANGE: f32 = 60.0;
const TREBLE_LIFT: f32 = 3.0;
/// Amplitude → dB, and the smallest amplitude considered (avoids log(0)).
const DB_PER_DECADE: f32 = 20.0;
const MIN_AMPLITUDE: f32 = 1e-9;
/// Hann window coherent gain (normalizes peak amplitudes).
const HANN_COHERENT_GAIN: f32 = 0.5;
/// Pulse request tags of the setup sequence.
const TAG_AUTH: u32 = 0;
const TAG_CLIENT_NAME: u32 = 1;
const TAG_SERVER_INFO: u32 = 2;
const TAG_SINK_LIST: u32 = 3;
const TAG_SINK_INPUT_LIST: u32 = 4;
const TAG_RECORD: u32 = 5;
/// Pause before reconnecting after a killed/transient capture stream error while
/// subscribers remain active.
const RECONNECT_RETRY: Duration = Duration::from_millis(500);
/// Longest backoff between failed routing re-check probes while keeping the
/// active capture running.
const PROBE_RETRY_MAX: Duration = Duration::from_secs(5);

struct Shared {
    levels: Mutex<Timeline>,
    subscribers: AtomicUsize,
    running: AtomicBool,
    /// When audible sound was last seen.
    last_sound: Mutex<Option<Instant>>,
}

fn shared() -> &'static Arc<Shared> {
    static S: OnceLock<Arc<Shared>> = OnceLock::new();
    S.get_or_init(|| Arc::new(Shared { levels: Mutex::new(Timeline::new()), subscribers: AtomicUsize::new(0), running: AtomicBool::new(false), last_sound: Mutex::new(None) }))
}

/// A subscription to the spectrum; capture stops when the last is dropped.
pub struct Spectrum(Arc<Shared>);

impl Spectrum {
    /// Band levels at this moment, `0..=1`, low to high frequency.
    pub fn bands(&self) -> [f32; BANDS] {
        self.0.levels.lock().unwrap_or_else(|e| e.into_inner()).at(Instant::now())
    }

    /// Sound was heard in the last second (silence / paused → `false`).
    pub fn is_active(&self) -> bool {
        self.0.last_sound.lock().unwrap_or_else(|e| e.into_inner()).is_some_and(|t| t.elapsed() < ACTIVE_WINDOW)
    }

    /// Capture is connected.
    pub fn is_running(&self) -> bool {
        self.0.running.load(Ordering::Relaxed)
    }
}

impl Clone for Spectrum {
    fn clone(&self) -> Self {
        self.0.subscribers.fetch_add(1, Ordering::SeqCst);
        Spectrum(self.0.clone())
    }
}

impl Drop for Spectrum {
    fn drop(&mut self) {
        self.0.subscribers.fetch_sub(1, Ordering::SeqCst);
    }
}

/// Subscribes, starting capture if needed. `None` without a sound server.
pub fn subscribe() -> Option<Spectrum> {
    pulseaudio::socket_path_from_env()?;
    let s = shared().clone();
    s.subscribers.fetch_add(1, Ordering::SeqCst);
    if !s.running.swap(true, Ordering::SeqCst) {
        let worker = s.clone();
        let spawned = std::thread::Builder::new().name("mandara-spectrum".into()).spawn(move || {
            work(&worker, |worker| {
                if let Err(err) = capture(worker) {
                    tracing::debug!("spectrum capture stopped: {err}");
                }
            });
        });
        if spawned.is_err() {
            s.running.store(false, Ordering::SeqCst);
        }
    }
    Some(Spectrum(s))
}

/// The capture thread: `capture` returns once nobody listens. Whoever
/// subscribed since then found it `running` and started none, so this one
/// goes on for them.
fn work(s: &Shared, mut capture: impl FnMut(&Shared)) {
    loop {
        capture(s);
        s.levels.lock().unwrap_or_else(|e| e.into_inner()).clear();
        s.running.store(false, Ordering::SeqCst);
        if s.subscribers.load(Ordering::SeqCst) == 0 || s.running.swap(true, Ordering::SeqCst) {
            return;
        }
    }
}

fn err(e: impl std::fmt::Display) -> String {
    e.to_string()
}

/// Candidate output sink considered when picking a `.monitor` source.
#[derive(Clone, Debug, PartialEq, Eq)]
struct MonitorCandidate {
    index: u32,
    name: String,
    running: bool,
    muted: bool,
    virtual_sink: bool,
    link_group: Option<String>,
}

impl MonitorCandidate {
    /// `muted`: nothing playing to it can be heard ([`crate::audio::heard::silent`]).
    fn new(facts: crate::audio::heard::SinkFacts, muted: bool) -> Self {
        Self {
            index: facts.index,
            name: facts.name,
            running: facts.running,
            muted,
            virtual_sink: facts.virtual_sink,
            link_group: facts.link_group,
        }
    }
}

/// Every output as a candidate, silent ones marked `muted`.
fn candidates(sinks: &[protocol::SinkInfo], streams: &[crate::audio::heard::StreamFacts]) -> Vec<MonitorCandidate> {
    use crate::audio::heard;
    let facts: Vec<heard::SinkFacts> = sinks.iter().map(heard::SinkFacts::of).collect();
    let muted: Vec<(u32, bool)> = sinks.iter().map(|s| (s.index, s.muted)).collect();
    let silent = heard::silent(&facts, &muted, streams, heard::easy_effects_output_for(&facts).as_deref());
    facts.into_iter().zip(silent).map(|(facts, (_, silent))| MonitorCandidate::new(facts, silent)).collect()
}

fn active_monitor_indices(sinks: &[MonitorCandidate], streams: &[crate::audio::StreamPlayback]) -> Vec<u32> {
    let facts: Vec<crate::audio::heard::SinkFacts> = sinks
        .iter()
        .map(|s| crate::audio::heard::SinkFacts {
            index: s.index,
            name: s.name.clone(),
            virtual_sink: s.virtual_sink,
            running: s.running,
            link_group: s.link_group.clone(),
            ..Default::default()
        })
        .collect();
    let sink_muted: Vec<(u32, bool)> = sinks.iter().map(|s| (s.index, s.muted)).collect();
    crate::audio::active_playback_sinks(streams, &facts, &sink_muted)
}

fn pick_monitor_source(default_sink: Option<&str>, sinks: &[MonitorCandidate], active_sink_indices: &[u32]) -> Option<String> {
    let default_name = default_sink.filter(|s| !s.is_empty());
    let default_cand = default_name.and_then(|name| sinks.iter().find(|s| s.name == name));
    let default_has_audio = default_cand.is_some_and(|d| !d.muted && (active_sink_indices.contains(&d.index) || (active_sink_indices.is_empty() && d.running)));
    if !default_has_audio {
        // When a game or app plays directly to a headset/USB sink while another
        // idle sink is set as default, monitor an active physical output first,
        // then an active virtual monitor (e.g. an effects sink on a non-default
        // device), before falling back to an idle default monitor.
        if let Some(active) = sinks.iter().find(|s| !s.virtual_sink && !s.muted && active_sink_indices.contains(&s.index)) {
            return Some(format!("{}.monitor", active.name));
        }
        if let Some(active_virtual) = sinks.iter().find(|s| s.virtual_sink && !s.muted && active_sink_indices.contains(&s.index)) {
            return Some(format!("{}.monitor", active_virtual.name));
        }
        if active_sink_indices.is_empty()
            && let Some(running) = sinks.iter().find(|s| !s.virtual_sink && !s.muted && s.running)
        {
            return Some(format!("{}.monitor", running.name));
        }
    }
    default_name.map(|name| format!("{name}.monitor"))
}

fn resolve_monitor_source(sock: &mut BufReader<UnixStream>, version: u16) -> Result<String, String> {
    protocol::write_command_message(sock.get_mut(), TAG_SERVER_INFO, &Command::GetServerInfo, version).map_err(err)?;
    let (_, info) = protocol::read_reply_message::<protocol::ServerInfo>(sock, version).map_err(|e| format!("server info: {e}"))?;
    let default_sink = info.default_sink_name.map(|s| s.to_string_lossy().into_owned());

    protocol::write_command_message(sock.get_mut(), TAG_SINK_LIST, &Command::GetSinkInfoList, version).map_err(err)?;
    let (_, sink_list) = protocol::read_reply_message::<protocol::SinkInfoList>(sock, version).map_err(|e| format!("sink list: {e}"))?;

    protocol::write_command_message(sock.get_mut(), TAG_SINK_INPUT_LIST, &Command::GetSinkInputInfoList, version).map_err(err)?;
    let (_, input_list) = protocol::read_reply_message::<protocol::SinkInputInfoList>(sock, version).map_err(|e| format!("sink input list: {e}"))?;
    let sinks = candidates(&sink_list, &input_list.iter().map(crate::audio::heard::StreamFacts::of).collect::<Vec<_>>());
    let streams: Vec<crate::audio::StreamPlayback> = input_list
        .into_iter()
        .map(|st| crate::audio::StreamPlayback::new(st.sink_index, st.corked, st.muted, crate::audio::heard::raw_prop(&st.props, "node.link-group")))
        .collect();

    let active_indices = active_monitor_indices(&sinks, &streams);
    pick_monitor_source(default_sink.as_deref(), &sinks, &active_indices).ok_or_else(|| "no default output".to_string())
}

/// Tracks pending routing re-checks after `notify_sink_change()` so failed
/// probes retry with bounded backoff until resolution succeeds.
struct RoutingProbe {
    epoch: u64,
    seen_epoch: u64,
    backoff: crate::runtime::Backoff,
    next_attempt: Instant,
}

impl RoutingProbe {
    fn new(epoch: u64) -> Self {
        Self {
            epoch,
            seen_epoch: epoch,
            backoff: crate::runtime::Backoff::new(RECONNECT_RETRY, PROBE_RETRY_MAX),
            next_attempt: Instant::now(),
        }
    }

    fn due(&mut self, now_epoch: u64, now: Instant) -> bool {
        if now_epoch == self.epoch {
            return false;
        }
        if now_epoch != self.seen_epoch {
            self.seen_epoch = now_epoch;
            self.backoff.reset();
            self.next_attempt = now;
            return true;
        }
        now >= self.next_attempt
    }

    fn mark_resolved(&mut self, resolved_epoch: u64, now: Instant) {
        self.epoch = resolved_epoch;
        self.seen_epoch = resolved_epoch;
        self.backoff.reset();
        self.next_attempt = now;
    }

    fn mark_failed(&mut self, now: Instant) {
        self.next_attempt = now + self.backoff.next_delay();
    }
}

/// Introduces a connection to the sound server: proves who it is, then says
/// its name. PipeWire answers no question about devices or streams before
/// it knows the name ("Permission denied"). Gives the protocol version both
/// sides speak.
fn greet(sock: &mut BufReader<UnixStream>) -> Result<u16, String> {
    let auth = protocol::AuthParams { version: crate::audio::PROTOCOL, supports_shm: false, supports_memfd: false, cookie: crate::audio::pulse_cookie() };
    protocol::write_command_message(sock.get_mut(), TAG_AUTH, &Command::Auth(auth), crate::audio::PROTOCOL).map_err(err)?;
    let (_, reply) = protocol::read_reply_message::<protocol::AuthReply>(sock, crate::audio::PROTOCOL).map_err(|e| format!("auth: {e}"))?;
    let version = crate::audio::PROTOCOL.min(reply.version);
    let mut props = protocol::Props::new();
    props.set(protocol::Prop::ApplicationName, CString::from(c"Mandara visualizer"));
    protocol::write_command_message(sock.get_mut(), TAG_CLIENT_NAME, &Command::SetClientName(props), version).map_err(err)?;
    protocol::read_reply_message::<protocol::SetClientNameReply>(sock, version).map_err(|e| format!("client name: {e}"))?;
    Ok(version)
}

/// The monitor to listen to now, asked on a connection of its own: the
/// recording one is busy with samples.
fn probe_monitor_source() -> Result<String, String> {
    let path = pulseaudio::socket_path_from_env().ok_or_else(|| "no sound server".to_string())?;
    ask_monitor_source(UnixStream::connect(path).map_err(err)?)
}

fn ask_monitor_source(stream: UnixStream) -> Result<String, String> {
    stream.set_read_timeout(Some(READ_TIMEOUT)).map_err(err)?;
    let mut sock = BufReader::new(stream);
    let version = greet(&mut sock)?;
    resolve_monitor_source(&mut sock, version)
}

fn capture(s: &Shared) -> Result<(), String> {
    // Everything the analysis loop touches is allocated once and reused across
    // any monitor switches (e.g. speaker → headset).
    let fft = FftPlanner::<f32>::new().plan_fft_forward(FFT);
    let window = hann_window();
    let mut ring: Vec<f32> = vec![0.0; FFT];
    let mut buf: Vec<u8> = Vec::new();
    let mut spectrum = vec![Complex::new(0.0f32, 0.0); FFT];
    let mut fft_scratch = vec![Complex::new(0.0f32, 0.0); fft.get_inplace_scratch_len()];
    let mut smooth = [0.0f32; BANDS];

    while s.subscribers.load(Ordering::SeqCst) > 0 {
        let res = capture_once(s, &fft, &window, &mut ring, &mut buf, &mut spectrum, &mut fft_scratch, &mut smooth);
        match res {
            Ok(Reconnect::Done) => return Ok(()),
            Ok(Reconnect::SwitchMonitor) => continue,
            Err(e) => {
                tracing::debug!("spectrum capture reconnecting: {e}");
                s.levels.lock().unwrap_or_else(|e| e.into_inner()).clear();
                smooth.fill(0.0);
                ring.fill(0.0);
                if s.subscribers.load(Ordering::SeqCst) == 0 {
                    return Err(e);
                }
                std::thread::sleep(RECONNECT_RETRY);
            }
        }
    }
    Ok(())
}

/// Listens to `monitor` without touching what plays: it asks for no
/// shorter step ([`BLOCK`]) and no lower latency, and it lets the output
/// rest once nothing plays (the flag tells PulseAudio, the property
/// PipeWire).
fn record_params(monitor: CString) -> protocol::RecordStreamParams {
    let mut props = protocol::Props::new();
    props.set(protocol::Prop::MediaName, CString::from(c"Spectrum"));
    props.set_bytes(c"node.passive", b"true\0");
    protocol::RecordStreamParams {
        source_name: Some(monitor),
        sample_spec: protocol::SampleSpec { format: protocol::SampleFormat::Float32Le, channels: 1, sample_rate: RATE },
        channel_map: protocol::ChannelMap::mono(),
        buffer_attr: protocol::stream::BufferAttr {
            max_length: u32::MAX,
            target_length: u32::MAX,
            pre_buffering: u32::MAX,
            minimum_request_length: u32::MAX,
            fragment_size: BLOCK * SAMPLE_BYTES as u32,
        },
        flags: protocol::stream::StreamFlags { no_inhibit_auto_suspend: true, ..Default::default() },
        props,
        ..Default::default()
    }
}

enum Reconnect {
    Done,
    SwitchMonitor,
}

#[allow(clippy::too_many_arguments)]
fn capture_once(
    s: &Shared,
    fft: &Arc<dyn rustfft::Fft<f32>>,
    window: &[f32],
    ring: &mut [f32],
    buf: &mut Vec<u8>,
    spectrum: &mut [Complex<f32>],
    fft_scratch: &mut [Complex<f32>],
    smooth: &mut [f32; BANDS],
) -> Result<Reconnect, String> {
    let path = pulseaudio::socket_path_from_env().ok_or("no sound server")?;
    let stream = UnixStream::connect(path).map_err(err)?;
    stream.set_read_timeout(Some(READ_TIMEOUT)).map_err(err)?;
    let mut sock = BufReader::new(stream);
    let version = greet(&mut sock)?;

    let mut routing = RoutingProbe::new(SINK_EPOCH.load(Ordering::Relaxed));
    let monitor_name = resolve_monitor_source(&mut sock, version)?;
    let monitor = CString::new(monitor_name.clone()).map_err(err)?;

    protocol::write_command_message(sock.get_mut(), TAG_RECORD, &Command::CreateRecordStream(record_params(monitor)), version).map_err(err)?;
    let (_, rec) = protocol::read_reply_message::<protocol::CreateRecordStreamReply>(&mut sock, version).map_err(|e| format!("record {}: {e}", monitor_name))?;
    if rec.sample_spec.format != protocol::SampleFormat::Float32Le {
        return Err(format!("unexpected sample format {:?}", rec.sample_spec.format));
    }

    let edges = band_edges(rec.sample_spec.sample_rate as f32);
    // Automatic gain: quiet content (speech, low volume) still fills the
    // range; the ceiling follows peaks up fast and relaxes slowly.
    let mut ceiling = GAIN_FLOOR;
    // Samples taken in since the last analysis.
    let mut fresh = 0;

    while s.subscribers.load(Ordering::SeqCst) > 0 {
        let now_epoch = SINK_EPOCH.load(Ordering::Relaxed);
        let now = Instant::now();
        if routing.due(now_epoch, now) {
            match probe_monitor_source() {
                Ok(next) => {
                    routing.mark_resolved(now_epoch, now);
                    if next != monitor_name {
                        return Ok(Reconnect::SwitchMonitor);
                    }
                }
                Err(e) => {
                    tracing::debug!("spectrum output check: {e}");
                    routing.mark_failed(now);
                }
            }
        }
        let desc = match protocol::read_descriptor(&mut sock) {
            Ok(d) => d,
            Err(e) if is_timeout(&e) => continue,
            Err(e) => return Err(err(e)),
        };
        if desc.channel == u32::MAX {
            // Server command (e.g. stream moved/killed): read and handle.
            let (_, msg) = protocol::Command::read_tag_prefixed(&mut sock, version).map_err(err)?;
            if matches!(msg, Command::RecordStreamKilled(_)) {
                return Err("stream killed".into());
            }
            continue;
        }
        buf.resize(desc.length as usize, 0);
        sock.read_exact(buf).map_err(err)?;
        let came = Instant::now();
        let mut rest = &buf[buf.len().saturating_sub(NEWEST_HOPS * HOP * SAMPLE_BYTES)..];
        while let Some(part) = next_part(&mut rest, &mut fresh) {
            push_samples(ring, part);
            if fresh < HOP {
                continue;
            }
            fresh = 0;
            let peak = ring[FFT - PEAK_WINDOW..].iter().fold(0.0f32, |m, x| m.max(x.abs()));
            if peak > AUDIBLE_PEAK {
                *s.last_sound.lock().unwrap_or_else(|e| e.into_inner()) = Some(came);
            }
            for ((c, x), w) in spectrum.iter_mut().zip(ring.iter()).zip(window) {
                *c = Complex::new(x * w, 0.0);
            }
            fft.process_with_scratch(spectrum, fft_scratch);
            let mut levels = fold(spectrum, &edges);
            let loudest = levels.iter().copied().fold(0.0f32, f32::max);
            ceiling = if loudest > ceiling { loudest } else { (ceiling * GAIN_DECAY).max(GAIN_FLOOR) };
            for l in &mut levels {
                *l = (*l / ceiling).clamp(0.0, 1.0);
            }
            for (st, l) in smooth.iter_mut().zip(levels) {
                // Fast attack, slow release.
                *st += (l - *st) * if l > *st { ATTACK } else { RELEASE };
            }
            s.levels.lock().unwrap_or_else(|e| e.into_inner()).push(*smooth, came);
        }
    }
    Ok(Reconnect::Done)
}

/// The Hann window over one FFT frame.
fn hann_window() -> Vec<f32> {
    (0..FFT).map(|i| HANN_HALF - HANN_HALF * (std::f32::consts::TAU * i as f32 / FFT as f32).cos()).collect()
}

/// The next stretch of a block, up to where the next analysis is due.
/// `fresh` counts the samples taken in since the last one.
fn next_part<'a>(rest: &mut &'a [u8], fresh: &mut usize) -> Option<&'a [u8]> {
    let n = (rest.len() / SAMPLE_BYTES).min(HOP - *fresh);
    let (part, more) = rest.split_at(n * SAMPLE_BYTES);
    *rest = more;
    *fresh += n;
    (n > 0).then_some(part)
}

/// Appends little-endian `f32` samples to the sliding analysis window
/// (a broken one, which would spoil every level after it, as silence):
/// one block move per fragment (not one shift per sample) and no
/// allocation.
fn push_samples(ring: &mut [f32], bytes: &[u8]) {
    let n = bytes.len() / SAMPLE_BYTES;
    // Only the newest `ring.len()` samples matter.
    let skip = n.saturating_sub(ring.len());
    let keep = n - skip;
    let len = ring.len();
    ring.copy_within(keep.., 0);
    for (dst, c) in ring[len - keep..].iter_mut().zip(bytes.as_chunks::<SAMPLE_BYTES>().0.iter().skip(skip)) {
        let sample = f32::from_le_bytes([c[0], c[1], c[2], c[3]]);
        *dst = if sample.is_finite() { sample } else { 0.0 };
    }
}

fn is_timeout(e: &protocol::ProtocolError) -> bool {
    matches!(e, protocol::ProtocolError::Io(io) if matches!(io.kind(), std::io::ErrorKind::WouldBlock | std::io::ErrorKind::TimedOut))
}

/// FFT bin ranges for log-spaced bands between LOW_HZ and HIGH_HZ.
fn band_edges(rate: f32) -> Vec<(usize, usize)> {
    let bin_hz = rate / FFT as f32;
    (0..BANDS)
        .map(|b| {
            let f0 = LOW_HZ * (HIGH_HZ / LOW_HZ).powf(b as f32 / BANDS as f32);
            let f1 = LOW_HZ * (HIGH_HZ / LOW_HZ).powf((b + 1) as f32 / BANDS as f32);
            let lo = ((f0 / bin_hz) as usize).max(1);
            let hi = ((f1 / bin_hz) as usize).max(lo + 1).min(FFT / 2);
            (lo, hi)
        })
        .collect()
}

/// Band levels `0..=1` from an FFT (dB mapped from −70..−10 dBFS, with a
/// gentle treble lift so high bands aren't always flat).
fn fold(spectrum: &[Complex<f32>], edges: &[(usize, usize)]) -> [f32; BANDS] {
    let mut out = [0.0f32; BANDS];
    // One-sided spectrum (×2) over the window's coherent gain.
    let norm = 2.0 / (FFT as f32 * HANN_COHERENT_GAIN);
    for (b, (lo, hi)) in edges.iter().enumerate() {
        let peak = spectrum[*lo..*hi].iter().map(|c| c.norm() * norm).fold(0.0f32, f32::max);
        let tilt = 1.0 + TREBLE_LIFT * b as f32 / BANDS as f32;
        let db = DB_PER_DECADE * (peak * tilt).max(MIN_AMPLITUDE).log10();
        out[b] = ((db - DB_FLOOR) / DB_RANGE).clamp(0.0, 1.0);
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    /// One panel closes as another opens: the new one finds the capture
    /// still running, though it has just seen that nobody listens.
    #[test]
    fn a_listener_that_arrives_as_the_capture_ends_is_heard() {
        let s = Shared { levels: Mutex::new(Timeline::new()), subscribers: AtomicUsize::new(0), running: AtomicBool::new(true), last_sound: Mutex::new(None) };
        let mut captures = 0;
        work(&s, |s| {
            captures += 1;
            if captures == 1 {
                s.subscribers.fetch_add(1, Ordering::SeqCst);
                assert!(s.running.swap(true, Ordering::SeqCst), "it starts none of its own");
            } else {
                s.subscribers.fetch_sub(1, Ordering::SeqCst);
            }
        });
        assert_eq!(captures, 2, "captured again for it");
        assert!(!s.running.load(Ordering::SeqCst), "and ended with it");
    }

    /// PipeWire's rule: a client that hasn't said its name learns nothing
    /// about outputs, and every retry is refused again.
    #[test]
    fn a_change_of_output_is_asked_after_a_full_introduction() {
        let (ours, theirs) = UnixStream::pair().unwrap();
        let server = std::thread::spawn(move || {
            let mut sock = BufReader::new(theirs);
            let version = crate::audio::PROTOCOL;
            let mut named = false;
            while let Ok((seq, command)) = protocol::read_command_message(&mut sock, version) {
                let out = sock.get_mut();
                match command {
                    Command::Auth(_) => protocol::write_reply_message(out, seq, &protocol::AuthReply { version, ..Default::default() }, version),
                    Command::SetClientName(_) => {
                        named = true;
                        protocol::write_reply_message(out, seq, &protocol::SetClientNameReply { client_id: 7 }, version)
                    }
                    Command::GetServerInfo => {
                        let info = protocol::ServerInfo { default_sink_name: Some(CString::from(c"speakers")), ..Default::default() };
                        protocol::write_reply_message(out, seq, &info, version)
                    }
                    _ if !named => protocol::write_command_message(out, seq, &Command::Error(protocol::PulseError::AccessDenied), version),
                    Command::GetSinkInfoList => {
                        let sink = |index, name: &std::ffi::CStr| protocol::SinkInfo { index, name: name.into(), ..Default::default() };
                        protocol::write_reply_message(out, seq, &vec![sink(1, c"speakers"), sink(2, c"headset")], version)
                    }
                    Command::GetSinkInputInfoList => protocol::write_reply_message(out, seq, &vec![protocol::SinkInputInfo { sink_index: 2, name: c"song".into(), ..Default::default() }], version),
                    other => panic!("asked {other:?}"),
                }
                .unwrap();
            }
        });
        assert_eq!(ask_monitor_source(ours), Ok("headset.monitor".to_string()), "it follows the stream to the other output");
        server.join().unwrap();
    }

    #[test]
    fn a_tone_lights_its_band() {
        let edges = band_edges(RATE as f32);
        let fft = FftPlanner::<f32>::new().plan_fft_forward(FFT);
        let freq = 1000.0;
        let mut buf: Vec<Complex<f32>> = (0..FFT)
            .map(|i| {
                let w = 0.5 - 0.5 * (std::f32::consts::TAU * i as f32 / FFT as f32).cos();
                Complex::new(0.5 * (std::f32::consts::TAU * freq * i as f32 / RATE as f32).sin() * w, 0.0)
            })
            .collect();
        fft.process(&mut buf);
        let levels = fold(&buf, &edges);
        let loudest = levels.iter().enumerate().max_by(|a, b| a.1.total_cmp(b.1)).map(|(i, _)| i).unwrap();
        let (lo, hi) = edges[loudest];
        let bin_hz = RATE as f32 / FFT as f32;
        assert!((lo as f32 * bin_hz..=hi as f32 * bin_hz + bin_hz).contains(&freq), "band {loudest} {lo}..{hi}");
        assert!(levels[loudest] > 0.6);
        assert!(levels[0] < 0.3, "low band quiet: {}", levels[0]);
    }

    /// Sound is analysed once every [`HOP`] samples, whatever the size of
    /// the blocks it comes in.
    #[test]
    fn blocks_of_any_size_are_analysed_in_even_steps() {
        for block in [480, 512, 1024, 2048, 2400] {
            let bytes = vec![0u8; block * SAMPLE_BYTES];
            let (mut fresh, mut since, mut steps) = (0, 0, 0);
            for _ in 0..90 {
                let mut rest = bytes.as_slice();
                while let Some(part) = next_part(&mut rest, &mut fresh) {
                    since += part.len() / SAMPLE_BYTES;
                    if fresh == HOP {
                        assert_eq!(since, HOP, "{block}");
                        (fresh, since, steps) = (0, 0, steps + 1);
                    }
                }
            }
            assert_eq!(steps, 90 * block / HOP, "{block}");
        }
    }

    /// Listening never makes the sound server work in shorter steps than
    /// the music asks for, nor keeps an output awake.
    #[test]
    fn listening_leaves_what_plays_alone() {
        let params = record_params(c"speakers.monitor".into());
        assert!(!params.flags.adjust_latency && !params.flags.early_requests);
        let asked = params.buffer_attr.fragment_size / SAMPLE_BYTES as u32;
        assert!(asked >= 2048 * RATE / 48_000, "PipeWire's longest step by default, not {asked} samples");
        assert!(params.flags.no_inhibit_auto_suspend, "PulseAudio may let an idle output rest");
        assert_eq!(crate::audio::heard::raw_prop(&params.props, "node.passive").as_deref(), Some("true"));
        let most = (NEWEST_HOPS * HOP) as u32;
        assert!(asked <= most, "a whole block is analysed");
    }

    /// Easy Effects' sink can say it is muted while it silences nothing.
    #[test]
    fn a_mute_that_silences_nothing_is_not_silence() {
        let mut sink = protocol::SinkInfo { index: 7, name: c"easyeffects_sink".into(), muted: true, ..Default::default() };
        assert!(candidates(std::slice::from_ref(&sink), &[])[0].muted, "an ordinary muted output is silent");
        sink.props.set_bytes(c"factory.name", b"support.null-audio-sink\0");
        sink.props.set_bytes(c"node.link-group", b"ee_sink_group\0");
        let speakers = |muted| protocol::SinkInfo { index: 1, name: c"speakers".into(), muted, ..Default::default() };
        let playing = [crate::audio::StreamPlayback::new(7, false, false, None)];
        let linked = [crate::audio::heard::StreamFacts { sink: 1, link_group: Some("ee_sink_group".into()) }];
        let active = |muted| active_monitor_indices(&candidates(&[speakers(muted), sink.clone()], &linked), &playing);
        assert_eq!(active(false), [7]);
        assert!(active(true).is_empty(), "the device it plays to is muted");
    }

    #[test]
    fn a_broken_sample_is_silence() {
        let mut ring = vec![1.0f32; 4];
        let bytes: Vec<u8> = [f32::NAN, f32::INFINITY, 0.5].iter().flat_map(|x| x.to_le_bytes()).collect();
        push_samples(&mut ring, &bytes);
        assert_eq!(ring, [1.0, 0.0, 0.0, 0.5]);
    }

    #[test]
    fn samples_slide_in_at_the_end() {
        let mut ring = vec![0.0f32; FFT];
        let bytes: Vec<u8> = [1.0f32, 2.0, 3.0].iter().flat_map(|x| x.to_le_bytes()).collect();
        push_samples(&mut ring, &bytes);
        assert_eq!(&ring[FFT - 3..], &[1.0, 2.0, 3.0]);
        push_samples(&mut ring, &4.0f32.to_le_bytes());
        assert_eq!(&ring[FFT - 4..], &[1.0, 2.0, 3.0, 4.0]);
        // More than a frame: only the newest samples stay.
        let many: Vec<u8> = (0..FFT + 5).flat_map(|i| (i as f32).to_le_bytes()).collect();
        push_samples(&mut ring, &many);
        assert_eq!(ring[0], 5.0);
        assert_eq!(ring[FFT - 1], (FFT + 4) as f32);
    }

    #[test]
    fn edges_are_increasing_and_in_range() {
        let e = band_edges(RATE as f32);
        assert_eq!(e.len(), BANDS);
        assert!(e.windows(2).all(|w| w[0].0 <= w[1].0));
        assert!(e.iter().all(|(lo, hi)| lo < hi && *hi <= FFT / 2));
    }

    #[test]
    fn monitor_selection_follows_active_game_sink_when_default_is_idle() {
        let speakers = MonitorCandidate { index: 1, name: "speakers".into(), running: false, muted: false, virtual_sink: false, link_group: None };
        let headset = MonitorCandidate { index: 2, name: "headset".into(), running: true, muted: false, virtual_sink: false, link_group: None };
        let sinks = [speakers.clone(), headset];

        // When default is idle and a headset has an active game stream, follow the headset monitor.
        assert_eq!(pick_monitor_source(Some("speakers"), &sinks, &[2]).as_deref(), Some("headset.monitor"));
        // When default itself is active, stick with default.
        assert_eq!(pick_monitor_source(Some("speakers"), &sinks, &[1, 2]).as_deref(), Some("speakers.monitor"));
        // When nothing is active anywhere, fall back to default.
        assert_eq!(pick_monitor_source(Some("speakers"), &[speakers], &[]).as_deref(), Some("speakers.monitor"));
    }

    #[test]
    fn monitor_selection_ignores_idle_loopback_streams() {
        let phys_a = MonitorCandidate { index: 1, name: "speakers".into(), running: true, muted: false, virtual_sink: false, link_group: None };
        let phys_b = MonitorCandidate { index: 2, name: "headset".into(), running: true, muted: false, virtual_sink: false, link_group: None };
        let phys_c = MonitorCandidate { index: 3, name: "hdmi".into(), running: false, muted: false, virtual_sink: false, link_group: None };
        let ee_virtual = MonitorCandidate { index: 4, name: "easyeffects".into(), running: false, muted: false, virtual_sink: true, link_group: Some("ee_group".into()) };
        let sinks = [phys_a, phys_b, phys_c, ee_virtual];

        let streams = [
            // Idle effects pass-through loopback on physical sink A.
            crate::audio::StreamPlayback::new(1, false, false, Some("ee_group".into())),
            // Actual game/app stream playing on physical sink B.
            crate::audio::StreamPlayback::new(2, false, false, None),
        ];
        let active = active_monitor_indices(&sinks, &streams);
        assert_eq!(active, vec![2]);
        // Even when A is the default sink (with a running loopback), select B.monitor.
        assert_eq!(pick_monitor_source(Some("speakers"), &sinks, &active).as_deref(), Some("headset.monitor"));
        // Even when C is idle default and A appears before B in list order, select B.monitor.
        assert_eq!(pick_monitor_source(Some("hdmi"), &sinks, &active).as_deref(), Some("headset.monitor"));
    }

    #[test]
    fn routing_probe_retries_failures_with_backoff_until_resolved() {
        let t0 = Instant::now();
        let mut probe = RoutingProbe::new(0);
        assert!(!probe.due(0, t0));
        // Epoch bumps to 1 -> due immediately.
        assert!(probe.due(1, t0));
        // Probe fails -> remains pending and enforces bounded backoff.
        probe.mark_failed(t0);
        assert!(!probe.due(1, t0 + Duration::from_millis(100)));
        assert!(probe.due(1, t0 + RECONNECT_RETRY));
        // A newer epoch bump preempts backoff immediately.
        probe.mark_failed(t0 + RECONNECT_RETRY);
        assert!(!probe.due(1, t0 + RECONNECT_RETRY + Duration::from_millis(10)));
        assert!(probe.due(2, t0 + RECONNECT_RETRY + Duration::from_millis(10)));
        // Successful probe consumes epoch 2 even when monitor did not change.
        probe.mark_resolved(2, t0 + RECONNECT_RETRY + Duration::from_millis(10));
        assert!(!probe.due(2, t0 + Duration::from_secs(10)));
    }

    #[test]
    fn monitor_selection_falls_back_to_active_virtual_sink_when_physical_sinks_idle() {
        let idle_default = MonitorCandidate { index: 1, name: "speakers".into(), running: false, muted: false, virtual_sink: false, link_group: None };
        let headset_phys = MonitorCandidate { index: 2, name: "headset".into(), running: true, muted: false, virtual_sink: false, link_group: None };
        let ee_virtual = MonitorCandidate { index: 4, name: "easyeffects".into(), running: true, muted: false, virtual_sink: true, link_group: Some("ee_group".into()) };
        let sinks = [idle_default, headset_phys, ee_virtual];

        let streams = [
            // App plays into virtual effects sink (`index: 4`), whose loopback feeds physical sink `2`.
            crate::audio::StreamPlayback::new(4, false, false, None),
            crate::audio::StreamPlayback::new(2, false, false, Some("ee_group".into())),
        ];
        let active = active_monitor_indices(&sinks, &streams);
        assert_eq!(active, vec![4]);
        assert_eq!(pick_monitor_source(Some("speakers"), &sinks, &active).as_deref(), Some("easyeffects.monitor"));
    }

    #[test]
    fn resolve_monitor_source_propagates_list_query_failures() {
        let (client, server) = UnixStream::pair().unwrap();
        let mut client_reader = BufReader::new(client);
        let server_thread = std::thread::spawn(move || {
            let mut srv_reader = BufReader::new(server);
            let _ = protocol::read_command_message(&mut srv_reader, crate::audio::PROTOCOL).unwrap();
            let info = protocol::ServerInfo {
                server_name: None,
                server_version: None,
                user_name: None,
                host_name: None,
                sample_spec: protocol::SampleSpec { format: protocol::SampleFormat::Float32Le, channels: 2, sample_rate: 48_000 },
                default_sink_name: Some(std::ffi::CString::new("speakers").unwrap()),
                default_source_name: None,
                cookie: 0,
                channel_map: Default::default(),
            };
            protocol::write_reply_message(srv_reader.get_mut(), TAG_SERVER_INFO, &info, crate::audio::PROTOCOL).unwrap();
            // Receive TAG_SINK_LIST then drop connection before replying so list query fails.
            let _ = protocol::read_command_message(&mut srv_reader, crate::audio::PROTOCOL);
        });
        let err = resolve_monitor_source(&mut client_reader, crate::audio::PROTOCOL).unwrap_err();
        assert!(err.contains("sink list"), "expected list query error, got: {err}");
        server_thread.join().unwrap();
    }
}
