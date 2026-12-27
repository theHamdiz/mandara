//! Live renderer pause rules, independent of the wallpaper painting backend,
//! and which codec a video wallpaper plays.

use std::path::Path;

use crate::backdrop::video;
use gpui::{App, Global, Subscription, Task};
use mandara_config::desktop::{VideoCodec, VideoDecode, WallpaperVideo};
use mandara_media::hw::{self, Codec};
use mandara_services::video_convert::TargetCodec;

struct Watch {
    _subscriptions: Vec<Subscription>,
    _locks: Task<()>,
}
impl Global for Watch {}

pub(crate) fn conditions(cx: &App) -> video::Conditions {
    video::Conditions {
        locked: crate::lock::is_locked(),
        screens_off: crate::powerctl::idle::manager(cx).is_some_and(|m| m.read(cx).screens_off()),
        on_battery: crate::powerctl::battery::on_battery(cx),
        ..Default::default()
    }
}

pub(crate) fn may_play(
    rules: &WallpaperVideo,
    output: &str,
    base: video::Conditions,
    cx: &App,
) -> bool {
    video::may_play(
        rules,
        &video::Conditions {
            covered: !crate::wallpaper::desktop_visible(output, cx),
            fullscreen: crate::wallpaper::fullscreen_on(output, cx),
            ..base
        },
    )
}

pub(crate) fn refresh(cx: &mut App) {
    let mut outputs = crate::plugins::external::live::shown()
        .into_iter()
        .map(|(output, _)| output)
        .collect::<Vec<_>>();
    if outputs.is_empty() {
        if cx.has_global::<Watch>() {
            cx.remove_global::<Watch>();
        }
        return;
    }
    if !cx.has_global::<Watch>() {
        watch(cx);
    }
    let mut rules = crate::state::config(cx)
        .read(cx)
        .get()
        .wallpaper
        .video
        .clone();
    remember(&rules);
    rules.still_frame = false;
    let conditions = conditions(cx);
    outputs.retain(|output| may_play(&rules, output, conditions, cx));
    crate::plugins::external::live::set_playing(&outputs);
}

fn watch(cx: &mut App) {
    let mut subscriptions = Vec::new();
    subscriptions.push(cx.observe(&crate::state::config(cx), |_, cx| refresh(cx)));
    if let Some(hub) = cx
        .try_global::<crate::hub::GlobalHub>()
        .map(|hub| hub.0.clone())
    {
        subscriptions.push(cx.observe(&hub, |_, cx| refresh(cx)));
    }
    subscriptions.push(cx.observe_global::<crate::overlays::Outputs>(refresh));
    if let Some(idle) = crate::powerctl::idle::manager(cx) {
        subscriptions.push(cx.observe(&idle, |_, cx| refresh(cx)));
    }
    if let Some(battery) = crate::powerctl::battery::policy(cx) {
        subscriptions.push(cx.observe(&battery, |_, cx| refresh(cx)));
    }
    let locks = crate::lock::subscribe();
    let locks = cx.spawn(async move |cx| {
        while locks.recv().await.is_ok() {
            cx.update(refresh);
        }
    });
    cx.set_global(Watch {
        _subscriptions: subscriptions,
        _locks: locks,
    });
}

/// The codec `path` should play as under `video`.
pub fn target_codec(path: &Path, video: &WallpaperVideo) -> Codec {
    target_codec_until(path, video, None, None)
}

fn target_codec_until(
    path: &Path,
    video: &WallpaperVideo,
    stop: Option<&std::sync::atomic::AtomicBool>,
    decoder: Option<&std::sync::Arc<std::sync::Mutex<Option<u32>>>>,
) -> Codec {
    match video.codec {
        VideoCodec::Av1 => Codec::Av1,
        VideoCodec::Vp9 => Codec::Vp9,
        VideoCodec::H264 => Codec::H264,
        VideoCodec::Auto => pick_auto(source_codec_until(path, stop, decoder), video.decode, hw::vaapi()),
    }
}

#[cfg(test)]
fn auto_target(path: &Path, decode: VideoDecode) -> Codec {
    pick_auto(source_codec(path), decode, hw::vaapi())
}

/// Codec Auto or a decode mode plays, given what this GPU can hardware-decode.
fn pick_auto(source: Option<Codec>, decode: VideoDecode, hw: &hw::Vaapi) -> Codec {
    match decode {
        // Software decode keeps the clip's own codec when it can be read:
        // converting H.264 to AV1 would make the CPU do more work.
        VideoDecode::Software => source.unwrap_or(Codec::Av1),
        VideoDecode::Hardware | VideoDecode::Auto if hw.any() => {
            hw.auto_target(source).unwrap_or(Codec::Av1)
        }
        // No VA-API: keep a codec ffmpeg can already play instead of
        // converting a working H.264 or VP9 clip to software AV1.
        VideoDecode::Hardware | VideoDecode::Auto => source.unwrap_or(Codec::Av1),
    }
}

/// Codec of the clip `path` when it can be read (ffmpeg, or native AV1).
pub fn source_codec(path: &Path) -> Option<Codec> {
    source_codec_until(path, None, None)
}

fn source_codec_until(
    path: &Path,
    stop: Option<&std::sync::atomic::AtomicBool>,
    decoder: Option<&std::sync::Arc<std::sync::Mutex<Option<u32>>>>,
) -> Option<Codec> {
    // A still picture has none; ffprobe would read all of it to say so.
    if !mandara_media::is_video(path) || stop.is_some_and(|stop| stop.load(std::sync::atomic::Ordering::Relaxed)) {
        return None;
    }
    if let Ok(p) = mandara_media::ffmpeg::probe_until(path, stop, decoder) {
        return p.codec;
    }
    if stop.is_some_and(|stop| stop.load(std::sync::atomic::Ordering::Relaxed)) {
        return None;
    }
    matches!(
        mandara_media::probe(path),
        mandara_media::Probe::Playable(_)
    )
    .then_some(Codec::Av1)
}

/// Whether `path` can play now without converting.
pub fn plays_now(path: &Path, video: &WallpaperVideo) -> bool {
    if !mandara_media::is_video(path) {
        return true;
    }
    let target = target_codec(path, video);
    if let Some(copy) = copy_for_target(path, target) {
        return can_play(&copy, target, video);
    }
    source_codec(path) == Some(target) && can_play(path, target, video)
}

fn can_play(path: &Path, codec: Codec, _video: &WallpaperVideo) -> bool {
    can_play_until(path, codec, None, None)
}

fn can_play_until(
    path: &Path,
    codec: Codec,
    stop: Option<&std::sync::atomic::AtomicBool>,
    decoder: Option<&std::sync::Arc<std::sync::Mutex<Option<u32>>>>,
) -> bool {
    if stop.is_some_and(|stop| stop.load(std::sync::atomic::Ordering::Relaxed)) {
        return false;
    }
    let decodes = || {
        mandara_media::ffmpeg::decodes_one_until(path, stop, decoder.cloned())
    };
    match codec {
        // Hardware decode is a preference. An AV1 clip the pure-Rust
        // decoder opens still plays when the GPU or ffmpeg cannot.
        Codec::Av1 => mandara_media::Demuxer::open_native(path).is_ok() || decodes(),
        _ => decodes(),
    }
}

/// Whether the converted copy, or the source when its codec already
/// matches, has a readable header. Slideshow scans use this instead of
/// decoding a frame of every clip.
pub fn readable_now(path: &Path, video: &WallpaperVideo) -> bool {
    if !mandara_media::is_video(path) {
        return true;
    }
    let target = target_codec(path, video);
    if let Some(copy) = copy_for_target(path, target) {
        return readable(&copy, target);
    }
    source_codec(path) == Some(target) && readable(path, target)
}

fn readable(path: &Path, codec: Codec) -> bool {
    match codec {
        Codec::Av1 => {
            mandara_media::Demuxer::open_native(path).is_ok()
                || mandara_media::ffmpeg::can_decode(path)
        }
        _ => mandara_media::ffmpeg::can_decode(path),
    }
}

/// Header-only form of [`source_plays`] for slideshow scans.
pub fn source_readable(path: &Path, _video: &WallpaperVideo) -> bool {
    if !mandara_media::is_video(path) {
        return true;
    }
    match source_codec(path) {
        Some(codec) => readable(path, codec),
        None => mandara_media::ffmpeg::can_decode(path),
    }
}

/// Whether the source file itself can play, even when Auto still wants a
/// copy in another codec. The slideshow and Surprise me keep such a clip;
/// conversion to the GPU's codec starts when it is shown.
pub fn source_plays(path: &Path, video: &WallpaperVideo) -> bool {
    if !mandara_media::is_video(path) {
        return true;
    }
    match source_codec(path) {
        Some(codec) if can_play(path, codec, video) => true,
        Some(_) | None => playable_copy(path).is_some()
            || (source_codec(path).is_none() && mandara_media::ffmpeg::decodes_one(path)),
    }
}

/// File playback opens for `path`. Runs on the decode thread, so it may
/// decode one frame: a source whose header names the target codec can
/// still fail to play, and then the cached copy that made the clip
/// acceptable is the file to open. A copy that fails later falls back to
/// the source in the player.
pub fn playing_file(path: &Path, video: &WallpaperVideo) -> std::path::PathBuf {
    playing_file_until(
        path,
        video,
        &std::sync::atomic::AtomicBool::new(false),
        &std::sync::Arc::new(std::sync::Mutex::new(None)),
    )
}

/// [`playing_file`] that stops when the desktop hides the clip. The probe
/// decoder is published on `decoder` so dropping the stream kills it.
pub fn playing_file_until(
    path: &Path,
    video: &WallpaperVideo,
    stop: &std::sync::atomic::AtomicBool,
    decoder: &std::sync::Arc<std::sync::Mutex<Option<u32>>>,
) -> std::path::PathBuf {
    if stop.load(std::sync::atomic::Ordering::Relaxed) {
        return path.to_path_buf();
    }
    let target = target_codec_until(path, video, Some(stop), Some(decoder));
    if let Some(copy) = copy_for_target(path, target)
        && can_play_until(&copy, target, Some(stop), Some(decoder))
    {
        return copy;
    }
    if stop.load(std::sync::atomic::Ordering::Relaxed) {
        return path.to_path_buf();
    }
    if source_codec_until(path, Some(stop), Some(decoder)) == Some(target)
        && can_play_until(path, target, Some(stop), Some(decoder))
    {
        return path.to_path_buf();
    }
    decodable_copy_until(path, video, stop, decoder).unwrap_or_else(|| path.to_path_buf())
}

/// The converted copy when the file is there, without decoding it. Size
/// lookups use this so a thumbnail does not start a decoder.
pub fn sized_file(path: &Path, video: &WallpaperVideo) -> std::path::PathBuf {
    let target = target_codec(path, video);
    if let Some(copy) = copy_for_target(path, target) {
        return copy;
    }
    if source_matches(path, target) {
        return path.to_path_buf();
    }
    playable_copy(path).unwrap_or_else(|| path.to_path_buf())
}

/// A readable converted copy, including one from an earlier codec choice.
pub fn cached_copy_plays(path: &Path) -> bool {
    playable_copy(path).is_some()
}

fn source_matches(path: &Path, target: Codec) -> bool {
    source_codec(path) == Some(target)
}

/// A converted copy from an earlier codec choice, when the source itself
/// cannot play and the current target has no copy yet.
fn playable_copy(path: &Path) -> Option<std::path::PathBuf> {
    for codec in [Codec::Av1, Codec::Vp9, Codec::H264] {
        if let Some(copy) = copy_for_target(path, codec)
            && readable(&copy, codec)
        {
            return Some(copy);
        }
    }
    None
}

/// A converted copy that decodes, including one from an earlier codec.
fn decodable_copy_until(
    path: &Path,
    _video: &WallpaperVideo,
    stop: &std::sync::atomic::AtomicBool,
    decoder: &std::sync::Arc<std::sync::Mutex<Option<u32>>>,
) -> Option<std::path::PathBuf> {
    for codec in [Codec::Av1, Codec::Vp9, Codec::H264] {
        if stop.load(std::sync::atomic::Ordering::Relaxed) {
            return None;
        }
        if let Some(copy) = copy_for_target(path, codec)
            && can_play_until(&copy, codec, Some(stop), Some(decoder))
        {
            return Some(copy);
        }
    }
    None
}

/// Current-recipe copy for `target`, or the earlier AV1 copy when that is
/// the codec playback wants and the new name is not there yet.
fn copy_for_target(path: &Path, target: Codec) -> Option<std::path::PathBuf> {
    mandara_media::convert::converted_as_file(path, target).or_else(|| {
        if target == Codec::Av1 {
            mandara_media::convert::converted_legacy_file(path)
        } else {
            None
        }
    })
}

/// Video settings the shell last applied. Studio has no live shell state,
/// so a missing snapshot falls back to the saved config without writing it.
pub fn current_video() -> WallpaperVideo {
    if let Some(video) = REMEMBERED.lock().ok().and_then(|slot| slot.clone()) {
        return video;
    }
    saved_video()
}

fn saved_video() -> WallpaperVideo {
    let Ok(bytes) = std::fs::read(mandara_config::paths::config_file()) else {
        return WallpaperVideo::default();
    };
    toml::from_slice::<mandara_config::ShellConfig>(&bytes)
        .map(|cfg| cfg.wallpaper.video)
        .unwrap_or_default()
}

static REMEMBERED: std::sync::Mutex<Option<WallpaperVideo>> = std::sync::Mutex::new(None);

fn remember(video: &WallpaperVideo) {
    if let Ok(mut slot) = REMEMBERED.lock() {
        *slot = Some(video.clone());
    }
}

/// Decode flags for the file playback actually opened. A converted copy is
/// the target codec, so this does not probe it again. Stops when the
/// desktop hides the clip.
pub fn decode_flags_for_until(
    play: &Path,
    source: &Path,
    video: &WallpaperVideo,
    stop: &std::sync::atomic::AtomicBool,
    decoder: &std::sync::Arc<std::sync::Mutex<Option<u32>>>,
) -> (bool, bool) {
    let target = target_codec_until(source, video, Some(stop), Some(decoder));
    // A fallback copy can be an earlier codec. Decode what the file is.
    let codec = source_codec_until(play, Some(stop), Some(decoder)).unwrap_or(target);
    let hw = hw::vaapi();
    let want_hw = match video.decode {
        VideoDecode::Software => false,
        VideoDecode::Hardware | VideoDecode::Auto => hw.supports(codec),
    };
    // Hardware is a preference. AV1 the GPU cannot decode stays on the
    // pure-Rust decoder instead of software ffmpeg.
    (needs_ffmpeg(want_hw, codec), want_hw)
}

/// ffmpeg is for hardware decode, or for a codec the pure-Rust decoder
/// does not play. AV1 stays native when VA-API cannot decode it.
fn needs_ffmpeg(want_hw: bool, codec: Codec) -> bool {
    want_hw || codec != Codec::Av1
}

pub fn target_convert(path: &Path, video: &WallpaperVideo) -> TargetCodec {
    match target_codec(path, video) {
        Codec::Av1 => TargetCodec::Av1,
        Codec::Vp9 => TargetCodec::Vp9,
        Codec::H264 => TargetCodec::H264,
    }
}

/// The copy until playback has failed on it, then the source.
pub fn fallback_file<'a>(source: &'a Path, copy: &'a Path, copy_failed: bool) -> &'a Path {
    if copy_failed && copy != source {
        source
    } else {
        copy
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn refreshing_without_live_scenes_needs_no_watch_or_shell_state() {
        gpui_platform::application()
            .with_windowing(gpui::WindowingRequest::Headless)
            .run(|cx| {
                refresh(cx);
                refresh(cx);
                assert!(!cx.has_global::<Watch>());
                cx.spawn(async |cx| cx.update(|cx| cx.quit())).detach();
            });
    }

    #[test]
    fn a_cancelled_playback_check_does_not_decode() {
        let stop = std::sync::atomic::AtomicBool::new(true);
        let decoder = std::sync::Arc::new(std::sync::Mutex::new(None));
        let path = Path::new("/no/such/clip.mp4");
        let started = std::time::Instant::now();
        let play = playing_file_until(path, &WallpaperVideo::default(), &stop, &decoder);
        assert_eq!(play, path);
        assert!(started.elapsed() < std::time::Duration::from_millis(200));
        assert!(decoder.lock().expect("decoder slot").is_none());
    }

    #[test]
    fn software_auto_stays_on_av1_when_the_clip_cannot_be_read() {
        let v = WallpaperVideo {
            decode: VideoDecode::Software,
            ..WallpaperVideo::default()
        };
        assert_eq!(auto_target(Path::new("/no/such.mp4"), v.decode), Codec::Av1);
    }

    #[test]
    fn without_vaapi_a_readable_clip_keeps_its_codec() {
        let none = hw::Vaapi::default();
        assert_eq!(
            pick_auto(Some(Codec::H264), VideoDecode::Auto, &none),
            Codec::H264
        );
        assert_eq!(
            pick_auto(Some(Codec::Vp9), VideoDecode::Hardware, &none),
            Codec::Vp9
        );
        assert_eq!(pick_auto(None, VideoDecode::Auto, &none), Codec::Av1);
    }

    #[test]
    fn polaris_auto_moves_av1_to_h264() {
        let polaris = hw::Vaapi {
            device: None,
            av1: false,
            vp9: false,
            h264: true,
        };
        assert_eq!(
            pick_auto(Some(Codec::Av1), VideoDecode::Auto, &polaris),
            Codec::H264
        );
        assert_eq!(
            pick_auto(Some(Codec::H264), VideoDecode::Auto, &polaris),
            Codec::H264
        );
    }

    #[test]
    fn explicit_codec_wins() {
        let v = WallpaperVideo {
            codec: VideoCodec::H264,
            ..WallpaperVideo::default()
        };
        assert_eq!(target_codec(Path::new("/clip.webm"), &v), Codec::H264);
    }

    #[test]
    fn hardware_av1_stays_native_without_vaapi() {
        assert!(!needs_ffmpeg(false, Codec::Av1));
        assert!(needs_ffmpeg(true, Codec::Av1));
        assert!(needs_ffmpeg(false, Codec::H264));
    }

    #[test]
    fn a_failed_copy_falls_back_to_the_source() {
        let source = Path::new("/clip.webm");
        let copy = Path::new("/cache/clip.mp4");
        assert_eq!(fallback_file(source, copy, false), copy);
        assert_eq!(fallback_file(source, copy, true), source);
        assert_eq!(fallback_file(source, source, true), source);
    }

    /// Asking about a picture never starts ffprobe: it has no codec, even
    /// where ffmpeg would name one.
    #[test]
    fn a_picture_has_no_codec() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("still.png");
        image::RgbImage::new(64, 64).save(&path).unwrap();
        assert_eq!(source_codec(&path), None);
        assert!(plays_now(&path, &WallpaperVideo::default()));
    }
}
