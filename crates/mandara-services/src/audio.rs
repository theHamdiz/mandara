//! Audio actor: default sink / source volume and mute over the PulseAudio
//! native protocol (pure Rust via the `pulseaudio` crate; works with
//! PipeWire's pipewire-pulse). A second connection subscribes to server
//! events so changes from any app show up instantly. On FreeBSD without a
//! sound server, the default OSS device is driven through `mixer(8)`.

use std::ffi::CString;
use std::io::BufReader;
use std::os::unix::net::UnixStream;
use std::time::Duration;

use pulseaudio::protocol::{self, ChannelVolume, Command, Volume};
use serde::Serialize;

use crate::actor::{Envelope, ServiceHandle, reply};

/// The PulseAudio protocol version Mandara asks for: the last one before
/// servers list each output's encodings. Mandara reads nothing newer, and the
/// `pulseaudio` crate turns a whole answer down for one encoding it doesn't
/// know (Dolby TrueHD or DTS-HD, which many HDMI outputs offer).
pub(crate) const PROTOCOL: u16 = 20;

/// Read timeout of the PulseAudio-protocol socket (IPC safety bound).
const PULSE_READ_TIMEOUT: Duration = Duration::from_secs(5);

pub mod heard;
pub mod mute;
mod desktop_limit;
#[cfg(target_os = "freebsd")]
mod oss;

/// Upper bound for boosted volume.
pub const MAX_VOLUME: f32 = 1.5;

/// The volume ceiling in effect (`[audio] overamplify`), as `f32` bits.
static VOLUME_LIMIT: std::sync::atomic::AtomicU32 = std::sync::atomic::AtomicU32::new(0x3FC0_0000); // 1.5

/// Sets the highest volume commands may set (`1.0` or [`MAX_VOLUME`]).
/// Size of the native protocol's auth cookie.
const PULSE_COOKIE_LEN: usize = 256;

/// The auth cookie for the PulseAudio protocol: the user's cookie file
/// when there is one (`$PULSE_COOKIE`, `~/.config/pulse/cookie`), else 256
/// zero bytes. pipewire-pulse (1.6.10, verified against a private server
/// with no cookie file anywhere) rejects an empty or short cookie as
/// `Invalid` but accepts any 256-byte one; PipeWire never writes a cookie
/// file itself, so a fresh account has none.
pub fn pulse_cookie() -> Vec<u8> {
    pulseaudio::cookie_path_from_env().and_then(|p| std::fs::read(p).ok()).filter(|c| c.len() == PULSE_COOKIE_LEN).unwrap_or_else(|| vec![0; PULSE_COOKIE_LEN])
}

/// Whether a PulseAudio-protocol server (PulseAudio, or PipeWire's
/// pipewire-pulse) is listening for this user (one stat, no connection).
pub fn sound_server_running() -> bool {
    pulseaudio::socket_path_from_env().is_some_and(|p| p.exists())
}

pub fn set_volume_limit(limit: f32) {
    VOLUME_LIMIT.store(limit.clamp(0.0, MAX_VOLUME).to_bits(), std::sync::atomic::Ordering::Relaxed);
}

/// The highest volume commands may set for a device.
pub fn volume_limit() -> f32 {
    allowed(stream_limit())
}

/// The same for one app, which no desktop's keys reach.
fn stream_limit() -> f32 {
    f32::from_bits(VOLUME_LIMIT.load(std::sync::atomic::Ordering::Relaxed))
}

pub use desktop_limit::allowed;
const NORM: f32 = 0x10000 as f32;
/// Re-read the server state at least this often (events cover changes).
const FALLBACK_POLL: Duration = Duration::from_secs(10);
/// Quiet time that coalesces a burst of server events into one re-read.
const EVENT_COALESCE: Duration = Duration::from_millis(40);
/// Back-off before reconnecting to a vanished server.
const RECONNECT_DELAY: Duration = Duration::from_secs(2);
/// Reconnect delays grow up to this while the sound server stays away.
const RECONNECT_MAX: Duration = Duration::from_secs(60);
/// Read timeout of the mixer watcher (how often it checks `alive()`).
const MIXER_ALIVE_CHECK: Duration = Duration::from_secs(1);
/// States buffered for the UI.
const UPDATE_QUEUE: usize = 8;
/// Commands buffered from the UI and CLI.
const COMMAND_QUEUE: usize = 32;

#[derive(Clone, Debug, Default, PartialEq, Serialize)]
pub struct Channel {
    /// Linear volume, `1.0` = 100 %.
    pub volume: f32,
    pub muted: bool,
    /// The device description ("Built-in Audio Analog Stereo").
    pub name: String,
    /// The device's server name (stable key for `[audio]` labels / hiding).
    pub device: String,
    /// The codec the link negotiated ("AAC", "SBC" …), for Bluetooth devices.
    pub codec: Option<String>,
}

#[derive(Clone, Debug, Default, PartialEq, Serialize)]
pub struct AudioState {
    pub available: bool,
    pub output: Channel,
    pub input: Channel,
    /// Global mute ("Mute all sound", [`mute`]) is on.
    pub all_muted: bool,
    /// At least one unmuted, uncorked audio playback stream is active on an unmuted output
    /// (covers Steam games, browsers, and apps without MPRIS).
    pub playback_active: bool,
    /// The desktop goes no higher than 100 % ([`allowed`]): part of the state
    /// so that sliders draw again when its switch is turned.
    pub held_to_full: bool,
}

#[derive(Clone, Debug, PartialEq)]
pub enum AudioCommand {
    SetVolume(f32),
    /// Relative change, e.g. `0.05`.
    AdjustVolume(f32),
    ToggleMute,
    SetMicVolume(f32),
    ToggleMicMute,
    /// Mutes or unmutes an input by name (`None`: the default input), e.g.
    /// the microphone a screen recording takes.
    SetInputMute(Option<String>, bool),
    /// Global mute on / off: every sink and app stream ([`mute`]).
    SetMuteAll(bool),
    ToggleMuteAll,
    /// Per-app volume (linear) for a group of app streams (sink inputs).
    SetStreamVolume(Vec<u32>, f32),
    /// Per-app mute for a group of app streams. While global mute is on this
    /// records your choice for when it is released instead ([`mute`]).
    SetStreamMute(Vec<u32>, bool),
    /// Sends app streams to another output (a [`Device::name`]).
    MoveStreams(Vec<u32>, String),
}

pub type AudioService = ServiceHandle<AudioState, AudioCommand>;

/// One authenticated protocol connection (shared with the sounds and
/// privacy actors).
pub(crate) struct Pulse {
    pub(crate) sock: BufReader<UnixStream>,
    pub(crate) version: u16,
    seq: u32,
}

impl Pulse {
    pub(crate) fn connect(name: &str) -> Result<Self, String> {
        let path = pulseaudio::socket_path_from_env().ok_or("no PulseAudio/PipeWire socket")?;
        let stream = UnixStream::connect(path).map_err(|e| e.to_string())?;
        stream.set_read_timeout(Some(PULSE_READ_TIMEOUT)).map_err(|e| e.to_string())?;
        let mut sock = BufReader::new(stream);
        let cookie = pulse_cookie();
        let auth = protocol::AuthParams { version: PROTOCOL, supports_shm: false, supports_memfd: false, cookie };
        protocol::write_command_message(sock.get_mut(), 0, &Command::Auth(auth), PROTOCOL).map_err(|e| e.to_string())?;
        let (_, reply) = protocol::read_reply_message::<protocol::AuthReply>(&mut sock, PROTOCOL).map_err(|e| e.to_string())?;
        let version = std::cmp::min(PROTOCOL, reply.version);
        let mut props = protocol::Props::new();
        props.set(protocol::Prop::ApplicationName, CString::new(name).map_err(|e| e.to_string())?);
        protocol::write_command_message(sock.get_mut(), 1, &Command::SetClientName(props), version).map_err(|e| e.to_string())?;
        protocol::read_reply_message::<protocol::SetClientNameReply>(&mut sock, version).map_err(|e| e.to_string())?;
        Ok(Self { sock, version, seq: 2 })
    }

    pub(crate) fn request<T: protocol::CommandReply>(&mut self, cmd: Command) -> Result<T, String> {
        self.seq += 1;
        protocol::write_command_message(self.sock.get_mut(), self.seq, &cmd, self.version).map_err(|e| e.to_string())?;
        protocol::read_reply_message::<T>(&mut self.sock, self.version).map(|(_, r)| r).map_err(|e| e.to_string())
    }

    /// Writes raw sample data to a stream channel (uploads, playback).
    pub(crate) fn write_data(&mut self, channel: u32, data: &[u8]) -> Result<(), String> {
        protocol::write_memblock(self.sock.get_mut(), channel, data, 0).map_err(|e| e.to_string())
    }

    pub(crate) fn ack(&mut self, cmd: Command) -> Result<(), String> {
        self.seq += 1;
        protocol::write_command_message(self.sock.get_mut(), self.seq, &cmd, self.version).map_err(|e| e.to_string())?;
        protocol::read_ack_message(&mut self.sock).map(|_| ()).map_err(|e| e.to_string())
    }

    fn defaults(&mut self) -> Result<(Option<CString>, Option<CString>), String> {
        let info: protocol::ServerInfo = self.request(Command::GetServerInfo)?;
        Ok((info.default_sink_name, info.default_source_name))
    }

    /// Like [`Self::defaults`], with the sink you actually hear: past a
    /// pass-through effects sink to the device behind it ([`heard`]).
    fn heard_defaults(&mut self) -> Result<(Option<CString>, Option<CString>), String> {
        let (sink, source) = self.defaults()?;
        let Some(default) = sink else { return Ok((None, source)) };
        let sinks: protocol::SinkInfoList = self.request(Command::GetSinkInfoList)?;
        let facts: Vec<heard::SinkFacts> = sinks.iter().map(heard::SinkFacts::of).collect();
        let name = default.to_string_lossy().into_owned();
        // Only an effects sink needs the streams and Easy Effects' settings.
        if !facts.iter().any(|s| s.name == name && s.volume_ignored) {
            return Ok((Some(default), source));
        }
        let inputs: protocol::SinkInputInfoList = self.request(Command::GetSinkInputInfoList)?;
        let streams: Vec<heard::StreamFacts> = inputs.iter().map(heard::StreamFacts::of).collect();
        let output = heard::easy_effects_output_for(&facts);
        let chosen = heard::heard(&name, &facts, &streams, output.as_deref());
        Ok((CString::new(chosen).ok().or(Some(default)), source))
    }

    fn sink(&mut self, name: CString) -> Result<protocol::SinkInfo, String> {
        self.request(Command::GetSinkInfo(protocol::GetSinkInfo { index: None, name: Some(name) }))
    }

    fn source(&mut self, name: CString) -> Result<protocol::SourceInfo, String> {
        self.request(Command::GetSourceInfo(protocol::GetSourceInfo { index: None, name: Some(name) }))
    }
}

/// Average linear volume of a channel set (`1.0` = 100 %).
pub fn linear(cv: &ChannelVolume) -> f32 {
    let ch = cv.channels();
    if ch.is_empty() {
        return 0.0;
    }
    ch.iter().map(|v| v.as_u32() as f32 / NORM).sum::<f32>() / ch.len() as f32
}

/// A channel set of `channels` channels at linear volume `v`.
pub fn uniform(channels: usize, v: f32) -> ChannelVolume {
    let mut cv = ChannelVolume::empty();
    let raw = Volume::from_u32_clamped((v.clamp(0.0, MAX_VOLUME) * NORM).round() as u32);
    for _ in 0..channels.max(1) {
        cv.push(raw);
    }
    cv
}

fn text(c: &Option<CString>) -> String {
    c.as_ref().map(|s| s.to_string_lossy().into_owned()).unwrap_or_default()
}

#[cfg(test)]
fn read_state(p: &mut Pulse) -> Result<AudioState, String> {
    read_snapshot(p).map(|(state, _)| state)
}

fn read_snapshot(p: &mut Pulse) -> Result<(AudioState, Vec<u32>), String> {
    desktop_limit::refresh();
    let (default_sink, source) = p.defaults()?;
    let sinks = p.request::<protocol::SinkInfoList>(Command::GetSinkInfoList).ok();
    let inputs = p.request::<protocol::SinkInputInfoList>(Command::GetSinkInputInfoList).ok();
    let facts: Vec<heard::SinkFacts> = sinks.as_ref().map(|list| list.iter().map(heard::SinkFacts::of).collect()).unwrap_or_default();
    let streams: Vec<heard::StreamFacts> = inputs.iter().flatten().map(heard::StreamFacts::of).collect();
    let effects_output = heard::easy_effects_output_for(&facts);
    let sink = match default_sink {
        Some(default) if inputs.is_some() => {
            let name = default.to_string_lossy().into_owned();
            CString::new(heard::heard(&name, &facts, &streams, effects_output.as_deref())).ok().or(Some(default))
        }
        default => default,
    };
    let mut state = AudioState { available: true, held_to_full: desktop_limit::held(), ..Default::default() };
    if let Some(name) = sink {
        let s = p.sink(name)?;
        state.output = Channel { volume: linear(&s.cvolume), muted: s.muted, name: text(&s.description), device: s.name.to_string_lossy().into_owned(), codec: heard::codec_label(&s.props) };
    }
    let mut active_sinks = Vec::new();
    if let (Some(sinks), Some(inputs)) = (sinks.as_deref(), inputs.as_deref()) {
        let muted: Vec<(u32, bool)> = sinks.iter().map(|s| (s.index, s.muted)).collect();
        let sink_muted = heard::silent(&facts, &muted, &streams, effects_output.as_deref());
        let stream_checks: Vec<StreamPlayback> = inputs
            .iter()
            .map(|i| StreamPlayback::new(i.sink_index, i.corked, i.muted, heard::raw_prop(&i.props, "node.link-group")))
            .collect();
        active_sinks = active_playback_sinks(&stream_checks, &facts, &sink_muted);
        state.playback_active = !active_sinks.is_empty();
    }
    // No microphone: the server names a placeholder default source that
    // doesn't resolve; the output is still there.
    if let Some(name) = source
        && let Ok(s) = p.source(name)
    {
        state.input = Channel { volume: linear(&s.cvolume), muted: s.muted, name: text(&s.description), device: s.name.to_string_lossy().into_owned(), codec: heard::codec_label(&s.props) };
    }
    Ok((state, active_sinks))
}

pub(crate) struct StreamPlayback {
    pub(crate) sink_index: u32,
    pub(crate) corked: bool,
    pub(crate) muted: bool,
    pub(crate) link_group: Option<String>,
}

impl StreamPlayback {
    pub(crate) fn new(sink_index: u32, corked: bool, muted: bool, link_group: Option<String>) -> Self {
        Self { sink_index, corked, muted, link_group }
    }
}

/// Returns sorted, deduplicated sink indices carrying active non-loopback
/// playback on sinks that `sink_muted` ([`heard::silent`]) says are heard.
pub(crate) fn active_playback_sinks(streams: &[StreamPlayback], sinks: &[heard::SinkFacts], sink_muted: &[(u32, bool)]) -> Vec<u32> {
    let mut active: Vec<u32> = streams
        .iter()
        .filter(|st| {
            if st.corked || st.muted {
                return false;
            }
            // Ignore an effects processor's idle pass-through loopback stream feeding a physical sink.
            let is_virtual_loopback = st.link_group.as_deref().is_some_and(|lg| {
                sinks.iter().any(|sf| sf.virtual_sink && sf.link_group.as_deref() == Some(lg))
            });
            if is_virtual_loopback {
                return false;
            }
            !sink_muted.contains(&(st.sink_index, true))
        })
        .map(|st| st.sink_index)
        .collect();
    active.sort_unstable();
    active.dedup();
    active
}

#[cfg(test)]
fn has_active_playback(streams: &[StreamPlayback], sinks: &[heard::SinkFacts], sink_muted: &[(u32, bool)]) -> bool {
    !active_playback_sinks(streams, sinks, sink_muted).is_empty()
}

/// Pure routing key so stream moves across non-default sinks still notify
/// spectrum capture even when `AudioState` itself stays identical.
#[derive(Clone, Debug, PartialEq, Eq)]
struct CaptureRouting {
    output_device: String,
    playback_active: bool,
    active_sinks: Vec<u32>,
}

fn capture_routing_changed(prev: &Option<CaptureRouting>, state: &AudioState, active_sinks: &[u32]) -> Option<CaptureRouting> {
    let next = CaptureRouting {
        output_device: state.output.device.clone(),
        playback_active: state.playback_active,
        active_sinks: active_sinks.to_vec(),
    };
    (prev.as_ref() != Some(&next)).then_some(next)
}

/// Switches global mute and starts its guard (it stops on its own).
fn set_mute_all(p: &mut Pulse, global: &mute::GlobalMute, on: bool) -> Result<String, String> {
    let r = global.set(p, on)?;
    global.ensure_watch();
    let what = if on { "all sound muted" } else { "sound restored" };
    Ok(format!("{what} ({} outputs, {} streams changed)", r.sinks, r.streams))
}

fn execute(p: &mut Pulse, state: &AudioState, command: AudioCommand, global: &mute::GlobalMute) -> Result<String, String> {
    // The switch may have moved since the last reading.
    if matches!(command, AudioCommand::SetVolume(_) | AudioCommand::AdjustVolume(_) | AudioCommand::SetMicVolume(_)) {
        desktop_limit::refresh();
    }
    let (sink, source) = p.heard_defaults()?;
    let set_sink = |p: &mut Pulse, v: f32| -> Result<String, String> {
        let v = v.clamp(0.0, volume_limit());
        let name = sink.clone().ok_or("no default output")?;
        let channels = p.sink(name.clone())?.cvolume.channels().len();
        p.ack(Command::SetSinkVolume(protocol::SetDeviceVolumeParams { device_index: None, device_name: Some(name), volume: uniform(channels, v) }))?;
        Ok(format!("{:.0}%", v.clamp(0.0, MAX_VOLUME) * 100.0))
    };
    match command {
        AudioCommand::SetVolume(v) => set_sink(p, v),
        AudioCommand::AdjustVolume(d) => set_sink(p, state.output.volume + d),
        AudioCommand::SetMicVolume(v) => {
            let v = v.clamp(0.0, volume_limit());
            let name = source.ok_or("no default input")?;
            let channels = p.source(name.clone())?.cvolume.channels().len();
            p.ack(Command::SetSourceVolume(protocol::SetDeviceVolumeParams { device_index: None, device_name: Some(name), volume: uniform(channels, v) }))?;
            Ok(format!("mic {:.0}%", v.clamp(0.0, MAX_VOLUME) * 100.0))
        }
        // Unmuting the output while everything is muted means "sound back".
        AudioCommand::ToggleMute if global.enabled() => set_mute_all(p, global, false),
        AudioCommand::SetMuteAll(on) => set_mute_all(p, global, on),
        AudioCommand::ToggleMuteAll => set_mute_all(p, global, !global.enabled()),
        AudioCommand::ToggleMute => {
            let name = sink.ok_or("no default output")?;
            let mute = !p.sink(name.clone())?.muted;
            p.ack(Command::SetSinkMute(protocol::SetDeviceMuteParams { device_index: None, device_name: Some(name), mute }))?;
            Ok(if mute { "muted" } else { "unmuted" }.into())
        }
        AudioCommand::ToggleMicMute => {
            let name = source.ok_or("no default input")?;
            let mute = !p.source(name.clone())?.muted;
            p.ack(Command::SetSourceMute(protocol::SetDeviceMuteParams { device_index: None, device_name: Some(name), mute }))?;
            Ok(if mute { "mic muted" } else { "mic unmuted" }.into())
        }
        AudioCommand::SetInputMute(name, mute) => {
            let name = match name.filter(|n| !n.is_empty()) {
                Some(n) => CString::new(n).map_err(|e| e.to_string())?,
                None => source.ok_or("no default input")?,
            };
            p.ack(Command::SetSourceMute(protocol::SetDeviceMuteParams { device_index: None, device_name: Some(name), mute }))?;
            Ok(if mute { "input muted" } else { "input unmuted" }.into())
        }
        AudioCommand::SetStreamVolume(indices, v) => {
            let v = v.clamp(0.0, stream_limit());
            for &index in &indices {
                let info: protocol::SinkInputInfo = p.request(Command::GetSinkInputInfo(index))?;
                let channels = info.cvolume.channels().len();
                p.ack(Command::SetSinkInputVolume(protocol::SetStreamVolumeParams { index, volume: uniform(channels, v) }))?;
            }
            Ok(format!("{:.0}%", v * 100.0))
        }
        AudioCommand::SetStreamMute(indices, mute) => {
            // While everything is muted, an app's mute is a choice for later.
            if !global.set_own_stream_mute(p, &indices, mute)? {
                for &index in &indices {
                    p.ack(Command::SetSinkInputMute(protocol::SetStreamMuteParams { index, mute }))?;
                }
            }
            Ok(if mute { "muted" } else { "unmuted" }.into())
        }
        AudioCommand::MoveStreams(indices, name) => {
            let device = CString::new(name).map_err(|e| e.to_string())?;
            for &index in &indices {
                p.ack(Command::MoveSinkInput(protocol::MoveStreamParams { index: Some(index), device_index: None, device_name: Some(device.clone()) }))?;
            }
            Ok("moved".into())
        }
    }
}

// ── Per-app mixer and device pickers ─────────────────────────────────────
// Synchronous one-shot calls on their own connection (Studio's mixer page
// and the `audio streams` / `audio devices` commands); [`watch_mixer`]
// pushes change notifications.

/// One application playback stream (a PulseAudio sink input).
#[derive(Clone, Debug, Default, PartialEq, Serialize)]
pub struct Stream {
    pub index: u32,
    /// The application's name (`application.name`, else the stream name).
    pub app: String,
    /// What it plays (`media.name`).
    pub media: String,
    /// Icon name from `application.icon_name`, if the app sets one.
    pub icon: Option<String>,
    /// Executable name (`application.process.binary`), for icon lookup.
    pub binary: Option<String>,
    /// `application.id` / Wayland app id when present.
    pub app_id: Option<String>,
    pub volume: f32,
    pub muted: bool,
    /// Paused (corked) streams are listed but dimmed.
    pub corked: bool,
    pub sink: u32,
    pub volume_writable: bool,
    /// Your own mute: `muted` normally; while global mute is on (which
    /// mutes every stream) the mute it will restore on release.
    pub own_muted: bool,
}

/// An output (sink) or input (source) device.
#[derive(Clone, Debug, Default, PartialEq, Serialize)]
pub struct Device {
    pub index: u32,
    /// Server name, used to select the device.
    pub name: String,
    pub description: String,
    pub is_default: bool,
    pub volume: f32,
    pub muted: bool,
}

#[derive(Clone, Debug, Default, PartialEq, Serialize)]
pub struct Mixer {
    pub streams: Vec<Stream>,
    pub outputs: Vec<Device>,
    /// Inputs without sink monitors.
    pub inputs: Vec<Device>,
    /// Global mute is on (from the shell's saved record).
    pub all_muted: bool,
}

fn prop(props: &protocol::Props, p: protocol::Prop) -> Option<String> {
    props
        .get(p)
        .map(|b| String::from_utf8_lossy(b.strip_suffix(&[0]).unwrap_or(b)).trim().to_string())
        .filter(|s| !s.is_empty())
}

fn read_mixer(p: &mut Pulse) -> Result<Mixer, String> {
    let (default_sink, default_source) = p.defaults()?;
    let inputs: protocol::SinkInputInfoList = p.request(Command::GetSinkInputInfoList)?;
    let sinks: protocol::SinkInfoList = p.request(Command::GetSinkInfoList)?;
    let sources: protocol::SourceInfoList = p.request(Command::GetSourceInfoList)?;
    let global = mute::MuteState::load(&mute::state_path());
    // The equalizer is a step on the way to an output, not an output or an
    // app: while it is the default, the device it plays to is shown as the
    // default instead.
    let equalizer_out = default_sink.as_ref().and_then(|d| sinks.iter().find(|s| s.name == *d)).filter(|s| heard::is_equalizer(&s.props)).and_then(|_| inputs.iter().find(|i| heard::is_equalizer(&i.props))).map(|i| i.sink_index);
    let streams = inputs
        .into_iter()
        .filter(|s| !heard::is_equalizer(&s.props))
        .map(|s| {
            let app = prop(&s.props, protocol::Prop::ApplicationName).unwrap_or_else(|| s.name.to_string_lossy().into_owned());
            Stream {
                index: s.index,
                media: prop(&s.props, protocol::Prop::MediaName).filter(|m| *m != app).unwrap_or_default(),
                icon: prop(&s.props, protocol::Prop::ApplicationIconName),
                binary: prop(&s.props, protocol::Prop::ApplicationProcessBinary),
                app_id: prop(&s.props, protocol::Prop::ApplicationId),
                own_muted: global.own_mute(s.index, &mute::restore_key(&s.props, &s.name.to_string_lossy()), s.muted),
                app,
                volume: linear(&s.cvolume),
                muted: s.muted,
                corked: s.corked,
                sink: s.sink_index,
                volume_writable: s.volume_writable || s.has_volume,
            }
        })
        .collect();
    let outputs = sinks
        .into_iter()
        .filter(|s| !heard::is_equalizer(&s.props))
        .map(|s| Device {
            index: s.index,
            is_default: equalizer_out.map_or(default_sink.as_ref() == Some(&s.name), |i| i == s.index),
            description: s.description.as_ref().map(|d| d.to_string_lossy().into_owned()).unwrap_or_else(|| s.name.to_string_lossy().into_owned()),
            name: s.name.to_string_lossy().into_owned(),
            volume: linear(&s.cvolume),
            muted: s.muted,
        })
        .collect();
    let inputs = sources
        .into_iter()
        .filter(|s| s.monitor_of_sink_index.is_none())
        .map(|s| Device {
            index: s.index,
            is_default: default_source.as_ref() == Some(&s.name),
            description: s.description.as_ref().map(|d| d.to_string_lossy().into_owned()).unwrap_or_else(|| s.name.to_string_lossy().into_owned()),
            name: s.name.to_string_lossy().into_owned(),
            volume: linear(&s.cvolume),
            muted: s.muted,
        })
        .collect();
    Ok(Mixer { streams, outputs, inputs, all_muted: global.enabled })
}

/// The default output and every sink, for the equalizer's routing.
pub(crate) fn equalizer_snapshot() -> Result<crate::equalizer::route::Snapshot, String> {
    let mut p = Pulse::connect("Mandara Equalizer")?;
    let (default, _) = p.defaults()?;
    let sinks: protocol::SinkInfoList = p.request(Command::GetSinkInfoList)?;
    let sinks = sinks
        .iter()
        .map(|s| crate::equalizer::route::Sink {
            name: s.name.to_string_lossy().into_owned(),
            description: text(&s.description),
            equalizer: heard::is_equalizer(&s.props),
            object_id: heard::raw_prop(&s.props, "object.id").and_then(|id| id.parse().ok()),
            priority: heard::raw_prop(&s.props, "priority.session").and_then(|p| p.parse().ok()).unwrap_or(0),
        })
        .collect();
    Ok(crate::equalizer::route::Snapshot { default: default.map(|d| d.to_string_lossy().into_owned()), sinks })
}

/// How many apps' streams play to the equalizer's sink (its own stream
/// excluded); 0 when it has none.
pub(crate) fn streams_on_equalizer() -> Result<usize, String> {
    let mut p = Pulse::connect("Mandara Equalizer")?;
    let sinks: protocol::SinkInfoList = p.request(Command::GetSinkInfoList)?;
    let Some(sink) = sinks.iter().find(|s| heard::is_equalizer(&s.props)).map(|s| s.index) else { return Ok(0) };
    let inputs: protocol::SinkInputInfoList = p.request(Command::GetSinkInputInfoList)?;
    Ok(inputs.iter().filter(|i| i.sink_index == sink && !heard::is_equalizer(&i.props)).count())
}

/// Application streams plus output / input devices, read once.
pub fn mixer() -> Result<Mixer, String> {
    #[cfg(target_os = "freebsd")]
    if Pulse::connect("Mandara Mixer").is_err() {
        return oss::mixer();
    }
    read_mixer(&mut Pulse::connect("Mandara Mixer")?)
}

/// Sets one application stream's volume (linear, `1.0` = 100 %).
pub fn set_stream_volume(index: u32, volume: f32) -> Result<(), String> {
    let mut p = Pulse::connect("Mandara Mixer")?;
    let info: protocol::SinkInputInfo = p.request(Command::GetSinkInputInfo(index))?;
    let channels = info.cvolume.channels().len();
    p.ack(Command::SetSinkInputVolume(protocol::SetStreamVolumeParams { index, volume: uniform(channels, volume) }))
}

pub fn set_stream_mute(index: u32, mute: bool) -> Result<(), String> {
    Pulse::connect("Mandara Mixer")?.ack(Command::SetSinkInputMute(protocol::SetStreamMuteParams { index, mute }))
}

/// Makes `name` (a [`Device::name`]) the default output.
pub fn set_default_output(name: &str) -> Result<(), String> {
    #[cfg(target_os = "freebsd")]
    if Pulse::connect("Mandara Mixer").is_err() {
        return oss::set_default(name);
    }
    let name = CString::new(name).map_err(|e| e.to_string())?;
    Pulse::connect("Mandara Mixer")?.ack(Command::SetDefaultSink(name))
}

/// Makes `name` the default input.
pub fn set_default_input(name: &str) -> Result<(), String> {
    #[cfg(target_os = "freebsd")]
    if Pulse::connect("Mandara Mixer").is_err() {
        return oss::set_default(name);
    }
    let name = CString::new(name).map_err(|e| e.to_string())?;
    Pulse::connect("Mandara Mixer")?.ack(Command::SetDefaultSource(name))
}

/// Sleeps up to `delay`, in slices, ending early once `alive` turns false.
fn sleep_while(alive: &impl Fn() -> bool, delay: Duration) {
    let until = std::time::Instant::now() + delay;
    while alive() && std::time::Instant::now() < until {
        std::thread::sleep(MIXER_ALIVE_CHECK.min(until.saturating_duration_since(std::time::Instant::now())));
    }
}

/// Calls `on_change` (from a background thread) whenever a stream, device
/// or the server defaults change. The watcher stops once `on_change`
/// returns `false` or `alive()` turns false (checked at least every second).
pub fn watch_mixer(alive: impl Fn() -> bool + Send + 'static, on_change: impl Fn() -> bool + Send + 'static) {
    let _ = std::thread::Builder::new().name("mandara-mixer-events".into()).spawn(move || {
        let mut backoff = crate::runtime::Backoff::new(RECONNECT_DELAY, RECONNECT_MAX);
        while alive() {
            let result = (|| -> Result<bool, String> {
                let mut p = Pulse::connect("Mandara Mixer (events)")?;
                p.sock.get_ref().set_read_timeout(Some(MIXER_ALIVE_CHECK)).map_err(|e| e.to_string())?;
                let mask = protocol::SubscriptionMask::SINK_INPUT | protocol::SubscriptionMask::SINK | protocol::SubscriptionMask::SOURCE | protocol::SubscriptionMask::SERVER;
                p.ack(Command::Subscribe(mask))?;
                backoff.reset();
                loop {
                    if !alive() {
                        return Ok(false);
                    }
                    match protocol::read_command_message(&mut p.sock, p.version) {
                        Ok((_, Command::SubscribeEvent(_))) => {
                            // Coalesce bursts (a new stream sends several events).
                            std::thread::sleep(EVENT_COALESCE);
                            if !on_change() {
                                return Ok(false);
                            }
                        }
                        Ok(_) => {}
                        Err(protocol::ProtocolError::Io(e)) if matches!(e.kind(), std::io::ErrorKind::WouldBlock | std::io::ErrorKind::TimedOut) => {}
                        Err(e) => return Err(e.to_string()),
                    }
                }
            })();
            if matches!(result, Ok(false)) {
                return;
            }
            if let Err(err) = &result {
                tracing::debug!("audio mixer events: {err}");
            }
            sleep_while(&alive, backoff.next_delay());
        }
    });
}

// ── Per-app outputs ──────────────────────────────────────────────────────

/// Whether stream properties match a route's app pattern (app name, binary,
/// app id or media role; case-insensitive).
pub fn route_matches(pattern: &str, props: &protocol::Props) -> bool {
    let want = pattern.trim().to_lowercase();
    !want.is_empty()
        && [protocol::Prop::ApplicationName, protocol::Prop::ApplicationProcessBinary, protocol::Prop::ApplicationId, protocol::Prop::MediaRole]
            .into_iter()
            .filter_map(|k| prop(props, k))
            .any(|v| v.to_lowercase() == want)
}

/// Moves new app streams to the output their route names. Runs while
/// `routes` is non-empty; replacing the routes restarts it.
pub struct RouteWatcher(std::sync::Arc<std::sync::atomic::AtomicBool>);

impl Drop for RouteWatcher {
    fn drop(&mut self) {
        self.0.store(false, std::sync::atomic::Ordering::Relaxed);
    }
}

/// Starts routing (`None` when there's nothing to route).
pub fn route_streams(routes: Vec<mandara_config::alerts::AudioRoute>) -> Option<RouteWatcher> {
    use std::sync::atomic::Ordering;
    let routes: Vec<_> = routes.into_iter().filter(|r| !r.app.trim().is_empty() && !r.output.trim().is_empty()).collect();
    if routes.is_empty() {
        return None;
    }
    let alive = std::sync::Arc::new(std::sync::atomic::AtomicBool::new(true));
    let flag = alive.clone();
    let _ = std::thread::Builder::new().name("mandara-audio-routes".into()).spawn(move || {
        let mut backoff = crate::runtime::Backoff::new(RECONNECT_DELAY, RECONNECT_MAX);
        while flag.load(Ordering::Relaxed) {
            let result = (|| -> Result<(), String> {
                let mut p = Pulse::connect("Mandara Shell (routes)")?;
                let mut events = Pulse::connect("Mandara Shell (route events)")?;
                events.sock.get_ref().set_read_timeout(Some(MIXER_ALIVE_CHECK)).map_err(|e| e.to_string())?;
                events.ack(Command::Subscribe(protocol::SubscriptionMask::SINK_INPUT))?;
                backoff.reset();
                loop {
                    if !flag.load(Ordering::Relaxed) {
                        return Ok(());
                    }
                    match protocol::read_command_message(&mut events.sock, events.version) {
                        Ok((_, Command::SubscribeEvent(ev)))
                            if ev.event_facility == protocol::SubscriptionEventFacility::SinkInput && ev.event_type == protocol::SubscriptionEventType::New =>
                        {
                            let Some(index) = ev.index else { continue };
                            let Ok(info) = p.request::<protocol::SinkInputInfo>(Command::GetSinkInputInfo(index)) else { continue };
                            if let Some(route) = routes.iter().find(|r| route_matches(&r.app, &info.props)) {
                                let name = CString::new(route.output.trim()).map_err(|e| e.to_string())?;
                                if let Err(err) = p.ack(Command::MoveSinkInput(protocol::MoveStreamParams { index: Some(index), device_index: None, device_name: Some(name) })) {
                                    tracing::debug!("audio: routing stream {index} to {}: {err}", route.output);
                                }
                            }
                        }
                        Ok(_) => {}
                        Err(protocol::ProtocolError::Io(e)) if matches!(e.kind(), std::io::ErrorKind::WouldBlock | std::io::ErrorKind::TimedOut) => {}
                        Err(e) => return Err(e.to_string()),
                    }
                }
            })();
            if let Err(err) = result {
                tracing::debug!("audio routes: {err}");
                sleep_while(&|| flag.load(Ordering::Relaxed), backoff.next_delay());
            }
        }
    });
    Some(RouteWatcher(alive))
}

type PulseJob = Box<dyn FnOnce(&mut Option<Pulse>) + Send>;

/// One thread that owns the actor's PulseAudio connection and runs its
/// blocking work in order. It sleeps in `recv` between jobs (no per-call
/// thread, no polling) and ends when the actor drops it.
struct PulseWorker {
    jobs: async_channel::Sender<PulseJob>,
}

impl PulseWorker {
    fn start() -> std::io::Result<Self> {
        let (jobs, rx) = async_channel::unbounded::<PulseJob>();
        std::thread::Builder::new().name("mandara-audio-pulse".into()).spawn(move || {
            let mut conn: Option<Pulse> = None;
            while let Ok(job) = rx.recv_blocking() {
                job(&mut conn);
            }
        })?;
        Ok(Self { jobs })
    }

    /// Runs `f` with the connection; `None` if the worker is gone (a job panicked).
    async fn run<T: Send + 'static>(&self, f: impl FnOnce(&mut Option<Pulse>) -> T + Send + 'static) -> Option<T> {
        let (tx, rx) = futures::channel::oneshot::channel();
        self.jobs.send(Box::new(move |conn| drop(tx.send(f(conn))))).await.ok()?;
        rx.await.ok()
    }
}

pub fn spawn_audio_service() -> AudioService {
    let (tx, updates) = async_channel::bounded(UPDATE_QUEUE);
    let (commands, rx) = async_channel::bounded::<Envelope<AudioCommand>>(COMMAND_QUEUE);
    // Server events (sink / source / server changes) wake the actor. One
    // pending wake-up is enough: it triggers a full re-read.
    let (poke_tx, poke_rx) = async_channel::bounded::<()>(1);
    // Set when the event connection subscribes: the server is back, so the
    // actor may reconnect at once instead of waiting out its backoff.
    let recovered = std::sync::Arc::new(std::sync::atomic::AtomicBool::new(false));
    let server_back = recovered.clone();
    // A dedicated thread: the Pulse protocol client blocks in `read(2)`,
    // which costs nothing while the server is quiet.
    let _ = std::thread::Builder::new().name("mandara-audio-events".into()).spawn(move || {
        let mut backoff = crate::runtime::Backoff::new(RECONNECT_DELAY, RECONNECT_MAX);
        loop {
            let result = (|| -> Result<(), String> {
                let mut p = Pulse::connect("Mandara Shell (events)")?;
                p.sock.get_ref().set_read_timeout(None).map_err(|e| e.to_string())?;
                p.ack(Command::Subscribe(
                    protocol::SubscriptionMask::SINK
                        | protocol::SubscriptionMask::SOURCE
                        | protocol::SubscriptionMask::SERVER
                        | protocol::SubscriptionMask::SINK_INPUT,
                ))?;
                backoff.reset();
                server_back.store(true, std::sync::atomic::Ordering::Release);
                if poke_tx.force_send(()).is_err() {
                    return Ok(());
                }
                loop {
                    let (_, event) = protocol::read_command_message(&mut p.sock, p.version).map_err(|e| e.to_string())?;
                    if matches!(event, Command::SubscribeEvent(_)) && poke_tx.force_send(()).is_err() {
                        return Ok(());
                    }
                }
            })();
            match result {
                Ok(()) => return,
                Err(err) => tracing::debug!("audio events: {err}"),
            }
            std::thread::sleep(backoff.next_delay());
        }
    });
    // Global mute: re-applied on start when it was on (the guard sweeps).
    let global = mute::GlobalMute::load(mute::state_path());
    global.ensure_watch();
    crate::runtime::spawn("audio", async move {
        use futures::FutureExt as _;
        let worker = match PulseWorker::start() {
            Ok(worker) => worker,
            Err(err) => {
                tracing::warn!("audio: cannot start the PulseAudio worker: {err}");
                let _ = tx.send(AudioState::default()).await;
                return;
            }
        };
        let mut last: Option<AudioState> = None;
        let mut last_routing: Option<CaptureRouting> = None;
        // While the sound server is absent, retries get further apart.
        let mut backoff = crate::runtime::Backoff::new(FALLBACK_POLL, RECONNECT_MAX * 5);
        let mut next_connect = std::time::Instant::now();
        loop {
            let all_muted = global.enabled();
            if recovered.swap(false, std::sync::atomic::Ordering::Acquire) {
                backoff.reset();
                next_connect = std::time::Instant::now();
            }
            let may_connect = std::time::Instant::now() >= next_connect;
            let (state, active_sinks) = worker.run(move |conn| {
                if conn.is_none() && may_connect {
                    *conn = Pulse::connect("Mandara Shell").ok();
                }
                match conn.as_mut().map(read_snapshot) {
                    Some(Ok((s, active_sinks))) => {
                        let playback_active = s.playback_active && !all_muted;
                        (AudioState { all_muted, playback_active, ..s }, active_sinks)
                    }
                    Some(Err(_)) => {
                        *conn = None; // reconnect next round
                        (AudioState::default(), Vec::new())
                    }
                    #[cfg(target_os = "freebsd")]
                    None => (AudioState { all_muted, ..oss::state().unwrap_or_default() }, Vec::new()),
                    #[cfg(not(target_os = "freebsd"))]
                    None => (AudioState::default(), Vec::new()),
                }
            })
            .await
            .unwrap_or_default();
            if may_connect {
                // `state.available` follows the connection.
                if state.available {
                    backoff.reset();
                    next_connect = std::time::Instant::now();
                } else {
                    next_connect = std::time::Instant::now() + backoff.next_delay();
                }
            }
            if let Some(next_routing) = capture_routing_changed(&last_routing, &state, &active_sinks) {
                crate::spectrum::notify_sink_change();
                last_routing = Some(next_routing);
            }
            if last.as_ref() != Some(&state) {
                if tx.send(state.clone()).await.is_err() {
                    return;
                }
                last = Some(state.clone());
            }
            // Wait for a command, a server event, or the slow fallback poll.
            futures::select! {
                cmd = rx.recv().fuse() => {
                    let Ok(Envelope { command, reply: r }) = cmd else { return };
                    let global = global.clone();
                    let result = worker
                        .run(move |conn| match conn.as_mut() {
                            Some(p) => execute(p, &state, command, &global),
                            #[cfg(target_os = "freebsd")]
                            None if state.available => oss::execute(&state, command),
                            None => Err(mandara_i18n::t("The audio server is unavailable").into()),
                        })
                        .await
                        .unwrap_or_else(|| Err(mandara_i18n::t("The audio server is unavailable").into()));
                    reply(&r, result);
                }
                poke = poke_rx.recv().fuse() => {
                    if poke.is_ok() {
                        // Coalesce the rest of the burst.
                        crate::runtime::sleep(EVENT_COALESCE).await;
                        while poke_rx.try_recv().is_ok() {}
                    } else {
                        crate::runtime::sleep(FALLBACK_POLL).await;
                    }
                }
                _ = crate::runtime::sleep(FALLBACK_POLL).fuse() => {}
            }
        }
    });
    ServiceHandle::new(updates, commands)
}

#[cfg(test)]
mod tests {
    #[test]
    fn the_pulse_cookie_is_always_full_size() {
        // pipewire-pulse refuses an empty or short cookie.
        assert_eq!(super::pulse_cookie().len(), super::PULSE_COOKIE_LEN);
    }

    use super::*;

    /// An HDMI output that offers encodings is read like any other: at our
    /// protocol version the server leaves them out of its answer.
    #[test]
    fn answers_carry_no_encodings() {
        let read = |version| {
            let hdmi = protocol::SinkInfo { name: c"hdmi".into(), formats: vec![protocol::FormatInfo::new(protocol::FormatEncoding::DtsIec61937)], ..protocol::SinkInfo::new_dummy(3) };
            let mut wire = Vec::new();
            protocol::write_reply_message(&mut std::io::Cursor::new(&mut wire), 1, &vec![hdmi], version).unwrap();
            protocol::read_reply_message::<protocol::SinkInfoList>(&mut std::io::Cursor::new(wire), version).unwrap().1.remove(0)
        };
        assert_eq!(read(PROTOCOL + 1).formats.len(), 1);
        let sink = read(PROTOCOL);
        assert!(sink.formats.is_empty());
        assert_eq!((sink.name.as_c_str(), sink.index), (c"hdmi", 3));
    }

    #[test]
    fn volume_conversions() {
        let cv = uniform(2, 0.5);
        assert_eq!(cv.channels().len(), 2);
        assert!((linear(&cv) - 0.5).abs() < 1e-4);
        assert!((linear(&uniform(1, 9.0)) - MAX_VOLUME).abs() < 1e-4, "clamped to the boost ceiling");
        assert_eq!(linear(&ChannelVolume::empty()), 0.0);
    }

    /// Read-only: lists streams and devices without changing anything.
    #[test]
    fn mixer_lists_devices_if_available() {
        if Pulse::connect("mandara-test").is_err() {
            return;
        }
        let m = mixer().unwrap();
        assert!(m.outputs.iter().filter(|d| d.is_default).count() <= 1);
        assert!(m.inputs.iter().all(|d| !d.name.ends_with(".monitor")), "sink monitors are not inputs");
        assert!(m.streams.iter().all(|s| !s.app.is_empty()));
    }

    #[test]
    fn props_strip_nul_terminators() {
        let mut props = protocol::Props::new();
        props.set(protocol::Prop::ApplicationName, CString::new("Firefox").unwrap());
        assert_eq!(prop(&props, protocol::Prop::ApplicationName).as_deref(), Some("Firefox"));
        assert_eq!(prop(&props, protocol::Prop::MediaName), None);
    }

    #[test]
    fn live_server_if_available() {
        if let Ok(mut p) = Pulse::connect("mandara-test") {
            let state = read_state(&mut p).unwrap();
            assert!(state.available);
        }
    }

    #[test]
    fn active_playback_covers_games_and_ignores_muted_corked_or_idle_effects() {
        let sinks = [
            heard::SinkFacts { index: 1, name: "speakers".into(), running: true, ..Default::default() },
            heard::SinkFacts { index: 2, name: "easyeffects".into(), virtual_sink: true, link_group: Some("ee_group".into()), ..Default::default() },
        ];
        let unmuted = [(1, false), (2, false)];

        // Uncorked unmuted game stream -> active playback even without MPRIS.
        let game = [StreamPlayback::new(1, false, false, None)];
        assert!(has_active_playback(&game, &sinks, &unmuted));

        // Paused (corked) or stream-muted -> inactive.
        assert!(!has_active_playback(&[StreamPlayback::new(1, true, false, None)], &sinks, &unmuted));
        assert!(!has_active_playback(&[StreamPlayback::new(1, false, true, None)], &sinks, &unmuted));

        // Target sink muted -> inactive.
        assert!(!has_active_playback(&game, &sinks, &[(1, true), (2, false)]));

        // Idle EasyEffects pass-through loopback alone -> inactive; real stream feeding it -> active.
        let idle_ee = [StreamPlayback::new(1, false, false, Some("ee_group".into()))];
        assert!(!has_active_playback(&idle_ee, &sinks, &unmuted));
        let active_ee = [
            StreamPlayback::new(1, false, false, Some("ee_group".into())),
            StreamPlayback::new(2, false, false, None),
        ];
        assert!(has_active_playback(&active_ee, &sinks, &unmuted));

        // Its sink is marked muted, which silences nothing: Easy Effects
        // takes the sound from before the mute. The device it plays to does.
        let [speakers, easy_effects] = sinks.clone();
        let ignoring = [speakers, heard::SinkFacts { volume_ignored: true, ..easy_effects }];
        let linked = [heard::StreamFacts { sink: 1, link_group: Some("ee_group".into()) }];
        let plays = |sinks: &[heard::SinkFacts], muted: &[(u32, bool)]| has_active_playback(&active_ee, sinks, &heard::silent(sinks, muted, &linked, None));
        assert!(plays(&ignoring, &[(1, false), (2, true)]), "music plays on");
        assert!(!plays(&ignoring, &[(1, true), (2, true)]), "the speakers are muted");
        assert!(!plays(&ignoring, &[(1, true), (2, false)]), "the speakers are muted");
        assert!(!plays(&sinks, &[(1, false), (2, true)]), "a sink that does heed its mute is silent");
    }

    #[test]
    fn routing_change_detects_stream_move_across_non_default_sinks() {
        let mut state = AudioState { available: true, playback_active: true, ..Default::default() };
        state.output.device = "speakers".into();

        let initial = capture_routing_changed(&None, &state, &[2]).expect("initial routing triggers probe");
        assert_eq!(capture_routing_changed(&Some(initial.clone()), &state, &[2]), None);
        // Moving playback from sink 2 to sink 3 leaves `AudioState` identical,
        // yet capture routing must still invalidate.
        let moved = capture_routing_changed(&Some(initial), &state, &[3]).expect("sink move must notify spectrum");
        assert_eq!(moved.active_sinks, vec![3]);
    }
}
