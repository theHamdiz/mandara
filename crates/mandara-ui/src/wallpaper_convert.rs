//! Video wallpapers that cannot play as they are.
//!
//! A clip whose codec already matches the target (`wallpaper.video.codec`,
//! Auto following the GPU) plays without a conversion. Anything else is
//! converted once, in the background, with the system's `ffmpeg`
//! ([`mandara_services::video_convert`]). The current wallpaper stays until
//! the copy is ready; then the clip is set and plays from the copy (the
//! config keeps the original path).
//!
//! * **One conversion at a time.** Choosing another wallpaper cancels the
//!   one running; its partial file is removed.
//! * **Never silent.** A clip that can't play (no `ffmpeg`, no AV1
//!   encoder, a damaged file) is refused with the reason: `wallpaper set`
//!   returns it, the picker and Studio show it, and a notification says it.
//!   A wallpaper the desktop fails to show for any other reason (a file
//!   removed, a clip that stops decoding) is reported once per session.
//! * **Bounded.** The worker is one thread for the job's lifetime; progress
//!   reaches the UI through a two-slot channel (stale values are dropped);
//!   the cache keeps at most [`CACHE_BYTES`] of converted clips.

use std::collections::HashSet;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};

use gpui::{App, Global};
use mandara_i18n::{t, tf};
use mandara_media::Probe;
use mandara_services::NotificationCommand;
use mandara_services::video_convert::{self, ConvertError};
use serde_json::{Value, json};

/// Converted clips kept in the cache; the oldest go past this.
pub const CACHE_BYTES: u64 = 2 * 1024 * 1024 * 1024;
/// Progress is reported in whole percents.
const PERCENT: f32 = 100.0;
/// Messages between the worker and the UI (progress is dropped when full).
const CHANNEL: usize = 2;
/// Sources whose failure was already reported, remembered this session.
const MAX_TOLD: usize = 64;

/// A shown video and the file identity last checked for conversion.
/// Replacing the file in place keeps the path, so size and mtime are part
/// of the key.
#[derive(Clone, Debug, PartialEq, Eq)]
struct ShownClip {
    path: PathBuf,
    len: u64,
    modified: u128,
}

fn shown_clip(path: &Path) -> ShownClip {
    let (len, modified) = std::fs::metadata(path)
        .ok()
        .map(|meta| {
            let modified = meta
                .modified()
                .ok()
                .and_then(|t| t.duration_since(std::time::UNIX_EPOCH).ok())
                .map(|d| d.as_nanos())
                .unwrap_or(0);
            (meta.len(), modified)
        })
        .unwrap_or((0, 0));
    ShownClip {
        path: path.to_path_buf(),
        len,
        modified,
    }
}
/// Wallpapers waiting to be converted after the running job (one per
/// display at most, in practice).
const MAX_WAITING: usize = 16;
/// Notification icon.
const ICON: &str = "image";
/// Held by the conversion running.
static ONE_AT_A_TIME: std::sync::Mutex<()> = std::sync::Mutex::new(());

/// What setting a wallpaper takes.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Verdict {
    /// It shows as it is (a picture, an AV1 clip or one already converted).
    Ready,
    /// A video to convert first.
    Convert,
    /// It can't be shown: the reason, for the person.
    Refuse(String),
}

/// File name for messages.
fn name(path: &Path) -> String {
    path.file_name()
        .map(|n| n.to_string_lossy().into_owned())
        .unwrap_or_else(|| path.display().to_string())
}

/// Whether `path` shows as it is, without a conversion (blocking: it
/// reads a video's header). Pictures always do.
pub fn shows_now(path: &Path) -> bool {
    shows_now_with(path, &mandara_config::desktop::WallpaperVideo::default())
}

pub fn shows_now_with(path: &Path, video: &mandara_config::desktop::WallpaperVideo) -> bool {
    crate::wallpaper_playback::plays_now(path, video)
}

/// File playback opens for `path`: the converted copy when the source
/// cannot play.
pub fn playback_file(path: &Path, video: &mandara_config::desktop::WallpaperVideo) -> PathBuf {
    crate::wallpaper_playback::playing_file(path, video)
}

/// Whether the slideshow and Surprise me may pick `path`. A clip that can
/// still play from its source stays in the pool even when Auto wants a
/// copy in another codec; [`ensure_shown`] converts it once it is shown.
pub fn in_rotation_with(path: &Path, video: &mandara_config::desktop::WallpaperVideo) -> bool {
    // A folder scan must not decode a frame of every clip. A header that
    // reads is enough to keep it; showing it converts or refuses it.
    crate::wallpaper_playback::readable_now(path, video)
        || crate::wallpaper_playback::source_readable(path, video)
        || crate::wallpaper_playback::cached_copy_plays(path)
}

/// What `path` needs before it can be the wallpaper (blocking: it reads
/// the file's header and asks `ffmpeg` for its encoders).
pub fn verdict(path: &Path) -> Verdict {
    verdict_for(path, &mandara_config::desktop::WallpaperVideo::default())
}

pub fn verdict_for(path: &Path, video: &mandara_config::desktop::WallpaperVideo) -> Verdict {
    let codec = crate::wallpaper_playback::target_convert(path, video);
    verdict_with_video(path, video, || video_convert::ready_for(codec))
}

/// [`verdict`] with the converter's availability given (tests).
pub fn verdict_with(path: &Path, converter: impl FnOnce() -> Result<(), ConvertError>) -> Verdict {
    verdict_with_video(
        path,
        &mandara_config::desktop::WallpaperVideo::default(),
        converter,
    )
}

/// [`verdict_with`] under an explicit video setting (tests, and a
/// wallpaper whose Auto target is not the source codec).
pub fn verdict_with_video(
    path: &Path,
    video: &mandara_config::desktop::WallpaperVideo,
    converter: impl FnOnce() -> Result<(), ConvertError>,
) -> Verdict {
    if !path.is_file() {
        return Verdict::Refuse(tf("No such file: {path}", &[("path", &path.display())]));
    }
    if !mandara_media::is_video(path) {
        return Verdict::Ready;
    }
    if crate::wallpaper_playback::plays_now(path, video) {
        return Verdict::Ready;
    }
    // The source still plays while Auto asks for another codec. Convert
    // when that copy can be made; otherwise keep showing the source.
    let source_plays = crate::wallpaper_playback::source_plays(path, video);
    match mandara_media::probe(path) {
        Probe::Playable(_) | Probe::NeedsConversion(_) => match converter() {
            Ok(()) => Verdict::Convert,
            Err(_) if source_plays => Verdict::Ready,
            Err(e) => Verdict::Refuse(tf(
                "{name} needs converting before it can play. {fix}",
                &[("name", &name(path)), ("fix", &e)],
            )),
        },
        Probe::Unreadable(_) if source_plays => Verdict::Ready,
        Probe::Unreadable(why) => Verdict::Refuse(tf(
            "Mandara can't play {name}: {reason}",
            &[("name", &name(path)), ("reason", &why)],
        )),
    }
}

struct Job {
    source: PathBuf,
    /// Codec this job is writing. A later request for another codec must
    /// not join it.
    codec: mandara_media::hw::Codec,
    /// Set it as the wallpaper when done (else it already is).
    apply: bool,
    /// The wallpaper when it started: one chosen since (in Studio, by the
    /// slideshow) wins over the clip once it's ready.
    was: Option<PathBuf>,
    generation: u64,
    cancel: Arc<AtomicBool>,
    /// Share done (`None`: the clip's length is unknown).
    progress: Option<f32>,
    /// File identity and video settings this attempt started with.
    identity: ShownClip,
    video_codec: mandara_config::desktop::VideoCodec,
    decode: mandara_config::desktop::VideoDecode,
    /// Request that owns this conversion. A newer request for the same
    /// clip replaces it when that request joins the job.
    request_token: u64,
}

/// A background retarget of the clip you chose keeps that choice, the
/// wallpaper it would replace, and the request that owns it. A new choice
/// supplies its own ownership.
fn inherit_choice(
    apply: bool,
    was: Option<PathBuf>,
    request_token: u64,
    job: Option<&Job>,
    source: &Path,
) -> (bool, Option<PathBuf>, u64) {
    if apply {
        (true, was, request_token)
    } else if let Some(job) = job.filter(|job| job.source == source && job.apply) {
        (true, job.was.clone(), job.request_token)
    } else {
        (false, was, request_token)
    }
}

/// Whether the codec or decode setting changed after a conversion check.
fn settings_changed(
    checked: &mandara_config::desktop::WallpaperVideo,
    now: &mandara_config::desktop::WallpaperVideo,
) -> bool {
    checked.codec != now.codec || checked.decode != now.decode
}

/// Join only the attempt that is converting this file, at this codec.
fn same_conversion(
    job: &Job,
    source: &Path,
    codec: mandara_media::hw::Codec,
    identity: &ShownClip,
) -> bool {
    job.source == source && job.codec == codec && job.identity == *identity
}

/// A conversion waiting for its codec probe, with the wallpaper that was
/// current when it was asked for.
struct Pending {
    source: PathBuf,
    apply: bool,
    was: Option<PathBuf>,
    token: u64,
    request_token: u64,
}

/// The conversion in progress and what was already reported.
#[derive(Default)]
pub struct Conversions {
    job: Option<Job>,
    generation: u64,
    /// Wallpapers the desktop couldn't show, converted after the running
    /// job (they never cancel a conversion you chose).
    waiting: Waiting,
    told: HashSet<PathBuf>,
    /// The last wallpaper refused or failed, and why (the picker shows it,
    /// even without a notification daemon).
    problem: Option<String>,
    /// Codec probes still running off the UI thread. The next waiting
    /// conversion starts only after the last one has planned its job.
    resolving: u32,
    /// The conversion whose codec is still being probed. A newer choice
    /// replaces it, and choosing another wallpaper can cancel it before
    /// the job exists.
    pending: Option<Pending>,
    pending_token: u64,
    /// The wallpaper the latest `request` asked for, and that request's
    /// token. A slower earlier check must not apply its clip, and an older
    /// refusal of the same path must not clear a newer request.
    wanted: Option<(PathBuf, u64)>,
    wanted_token: u64,
    /// A conversion that finished while a newer request was still being
    /// checked. It applies if that newer request is refused and the
    /// wallpaper has not changed.
    deferred: Option<(PathBuf, Option<PathBuf>)>,
    /// Clips whose conversion failed, with the file identity and the
    /// settings that failed. An unrelated success must not retry them.
    failed: Vec<(
        ShownClip,
        mandara_config::desktop::VideoCodec,
        mandara_config::desktop::VideoDecode,
    )>,
    /// Last `wallpaper.path` seen by [`note_wallpaper`]. A slideshow or
    /// Studio change updates the path without [`applied`].
    shown: Option<Option<PathBuf>>,
    /// Paths already checked for a target-codec copy, with the codec and
    /// decode mode that check used. A settings change checks again.
    ensured: Option<(
        Vec<ShownClip>,
        mandara_config::desktop::VideoCodec,
        mandara_config::desktop::VideoDecode,
    )>,
}
impl Global for Conversions {}

impl Conversions {
    /// The source being converted and its progress.
    pub fn running(&self) -> Option<(&Path, Option<f32>)> {
        self.job.as_ref().map(|j| (j.source.as_path(), j.progress))
    }

    fn tell(&mut self, path: &Path) -> bool {
        if self.told.len() >= MAX_TOLD {
            self.told.clear();
        }
        self.told.insert(path.to_path_buf())
    }

    /// Carries out `plan` for a request for `source` (`apply`: you chose
    /// it; `current`: the wallpaper now). `true`: start converting it.
    /// Whatever starts or joins leaves the waiting line, so it never
    /// converts a second time from there.
    fn request(
        &mut self,
        plan: Plan,
        source: &Path,
        apply: bool,
        current: Option<PathBuf>,
        request_token: u64,
    ) -> bool {
        let start = match plan {
            Plan::Join => {
                // Chosen again: it becomes the wallpaper when ready. The
                // token is the one this start captured, not a newer request
                // that has not joined yet.
                if let Some(job) = self.job.as_mut().filter(|_| apply) {
                    job.apply = true;
                    job.was = current;
                    if request_token != 0 {
                        job.request_token = request_token;
                    }
                }
                false
            }
            Plan::Wait => {
                self.waiting.push(source.to_path_buf());
                return false;
            }
            Plan::Replace(requeue) => {
                if let Some(old) = self.job.take() {
                    old.cancel.store(true, Ordering::Release);
                }
                if let Some(path) = requeue {
                    self.waiting.push(path);
                }
                true
            }
            Plan::Start => true,
        };
        self.waiting.remove(source);
        start
    }
}

enum Msg {
    Progress(Option<f32>),
    Done(Result<(), ConvertError>),
}

/// What a new conversion request does to the running job.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Plan {
    /// Nothing runs: start it.
    Start,
    /// The same clip is already converting: join it.
    Join,
    /// The desktop asked (not you) while another clip converts: wait.
    Wait,
    /// You chose it: it replaces the running job, whose clip waits again
    /// (`Some`) when the desktop had asked for it or still shows it.
    Replace(Option<PathBuf>),
}

/// How a request for `source` (`chosen`: by you, else by the desktop)
/// meets the running job (its clip, and whether it was chosen), with
/// `in_use` what the configuration shows now ([`in_use`]).
pub fn plan(
    running: Option<(&Path, bool)>,
    source: &Path,
    chosen: bool,
    in_use: &[PathBuf],
) -> Plan {
    match running {
        None => Plan::Start,
        Some((clip, _)) if clip == source => Plan::Join,
        Some(_) if !chosen => Plan::Wait,
        Some((clip, was_chosen)) => {
            let shown = in_use.iter().any(|used| used == clip);
            Plan::Replace((!was_chosen || shown).then(|| clip.to_path_buf()))
        }
    }
}

/// Wallpapers the desktop couldn't show, in the order it asked.
#[derive(Default, Debug)]
pub struct Waiting(Vec<PathBuf>);

impl Waiting {
    /// Queues `path` once (the oldest go past [`MAX_WAITING`]).
    pub fn push(&mut self, path: PathBuf) {
        if self.0.contains(&path) {
            return;
        }
        if self.0.len() >= MAX_WAITING {
            self.0.remove(0);
        }
        self.0.push(path);
    }

    /// Drops `path`: it converts now, or is done.
    pub fn remove(&mut self, path: &Path) {
        self.0.retain(|waiting| waiting != path);
    }

    /// The next one still in use (others are dropped: you chose another
    /// wallpaper since).
    pub fn next(&mut self, in_use: &[PathBuf]) -> Option<PathBuf> {
        while !self.0.is_empty() {
            let path = self.0.remove(0);
            if in_use.contains(&path) {
                return Some(path);
            }
        }
        None
    }
}

/// Every wallpaper the configuration can show now ([`wallpapers`]).
fn in_use(cx: &App) -> Vec<PathBuf> {
    wallpapers(&crate::state::config(cx).read(cx).get().wallpaper, false)
}

/// The wallpapers of `w`: the main one, its light / dark variants, each
/// display's own, and the slideshow's playlist while the slideshow plays
/// it (its clips come round again), or `whole_playlist` (the cache keeps
/// their copies for when it comes back on).
fn wallpapers(w: &mandara_config::WallpaperConfig, whole_playlist: bool) -> Vec<PathBuf> {
    let slideshow = &w.slideshow;
    let playlist = whole_playlist
        || (slideshow.enabled
            && slideshow.source == mandara_config::desktop::SlideshowSource::Playlist);
    w.path
        .iter()
        .chain(w.variants.light.iter())
        .chain(w.variants.dark.iter())
        .chain(w.variants.monitors.values())
        .chain(slideshow.playlist.iter().filter(|_| playlist))
        .map(|p| mandara_config::paths::expand_tilde(&p.to_string_lossy()))
        .collect()
}

/// Starts the next waiting conversion when nothing runs.
fn next_waiting(cx: &mut App) {
    if cx
        .try_global::<Conversions>()
        .is_none_or(|c| c.job.is_some() || c.resolving > 0)
    {
        return;
    }
    let used = in_use(cx);
    if let Some(path) = cx.global_mut::<Conversions>().waiting.next(&used) {
        start_soon(path, false, 0, cx);
    }
}

/// Why the last wallpaper chosen could not be used (cleared by the next).
pub fn problem(cx: &App) -> Option<String> {
    cx.try_global::<Conversions>()
        .and_then(|c| c.problem.clone())
}

/// The running conversion, for status lines (`None` when idle).
pub fn running(cx: &App) -> Option<(PathBuf, Option<f32>)> {
    cx.try_global::<Conversions>()
        .and_then(|c| c.running().map(|(p, f)| (p.to_path_buf(), f)))
}

/// `{ path, progress }` of the running conversion, or `null`.
pub fn status_json(cx: &App) -> Value {
    running(cx).map_or(
        Value::Null,
        |(path, p)| json!({ "path": path, "progress": p.map(|f| (f * PERCENT).round()) }),
    )
}

/// Says `path` can't be the wallpaper: a notification, and the picker's
/// status line.
fn refused(path: &Path, why: String, cx: &mut App) {
    tracing::warn!("wallpaper {}: {why}", path.display());
    cx.default_global::<Conversions>().problem = Some(why.clone());
    notify(
        tf(
            "Can't use {name} as the wallpaper",
            &[("name", &name(path))],
        ),
        why,
        cx,
    );
}

fn notify(summary: String, body: String, cx: &mut App) {
    crate::plugins::notifications::send(
        cx,
        NotificationCommand::Post {
            app: t("Wallpaper").into(),
            icon: ICON.into(),
            summary,
            body,
        },
    );
}

/// Sets `path` as the wallpaper once it can show: at once when it can,
/// after a background conversion when it needs one (the current wallpaper
/// stays meanwhile). `reply` gets what happened, or why it can't.
pub fn request(
    path: PathBuf,
    cx: &mut App,
    reply: impl FnOnce(Result<Value, String>, &mut App) + 'static,
) {
    // Asked for again: report its next failure even if one was shown.
    let state = cx.default_global::<Conversions>();
    state.told.remove(&path);
    state.failed.retain(|(clip, _, _)| clip.path != path);
    state.problem = None;
    state.wanted_token = state.wanted_token.saturating_add(1);
    let token = state.wanted_token;
    state.wanted = Some((path.clone(), token));
    let video = crate::state::config(cx)
        .read(cx)
        .get()
        .wallpaper
        .video
        .clone();
    cx.spawn(async move |cx| {
        let mut checked = video;
        let mut reply = Some(reply);
        loop {
            let probe = path.clone();
            let settings = checked.clone();
            let verdict = cx
                .background_executor()
                .spawn(async move { verdict_for(&probe, &settings) })
                .await;
            let again = cx.update(|cx| {
                if cx.default_global::<Conversions>().wanted.as_ref()
                    != Some(&(path.clone(), token))
                {
                    if let Some(reply) = reply.take() {
                        reply(
                            Err(t("Another wallpaper was chosen first").to_string()),
                            cx,
                        );
                    }
                    return None;
                }
                let now = crate::state::config(cx)
                    .read(cx)
                    .get()
                    .wallpaper
                    .video
                    .clone();
                if settings_changed(&checked, &now) {
                    // The verdict belongs to the settings it ran under.
                    // Keep this request's token and check again.
                    return Some(now);
                }
                match verdict {
                    Verdict::Ready => {
                        cx.default_global::<Conversions>().deferred = None;
                        crate::wallpaper::apply(path.clone(), cx);
                        if let Some(reply) = reply.take() {
                            reply(Ok(json!({ "path": path })), cx);
                        }
                    }
                    Verdict::Convert => {
                        start_soon(path.clone(), true, token, cx);
                        if let Some(reply) = reply.take() {
                            reply(Ok(json!({ "path": path, "converting": true })), cx);
                        }
                    }
                    Verdict::Refuse(why) => {
                        let owns = cx.default_global::<Conversions>().wanted.as_ref()
                            == Some(&(path.clone(), token));
                        if owns {
                            cx.default_global::<Conversions>().wanted = None;
                            reconsider_deferred(cx);
                        }
                        if let Some(reply) = reply.take() {
                            reply(Err(why), cx);
                        }
                    }
                }
                None
            });
            match again {
                Some(now) => checked = now,
                None => break,
            }
        }
    })
    .detach();
}

/// [`request`] from a click (the picker, plugins): a refusal becomes a
/// notification.
pub fn choose(path: PathBuf, cx: &mut App) {
    request(path.clone(), cx, move |result, cx| {
        if let Err(why) = result
            && why != t("Another wallpaper was chosen first")
        {
            refused(&path, why, cx);
        }
    });
}

/// The desktop could not show `path` (`error` says why). A video that
/// needs converting is converted (it is already the wallpaper); anything
/// else is reported once this session.
pub fn unshowable(path: PathBuf, error: String, cx: &mut App) {
    let state = cx.default_global::<Conversions>();
    if state.job.as_ref().is_some_and(|j| j.source == path) || state.told.contains(&path) {
        return;
    }
    let video = crate::state::config(cx)
        .read(cx)
        .get()
        .wallpaper
        .video
        .clone();
    cx.spawn(async move |cx| {
        let mut checked = video;
        loop {
            let probe = path.clone();
            let settings = checked.clone();
            let verdict = cx
                .background_executor()
                .spawn(async move { verdict_for(&probe, &settings) })
                .await;
            let again = cx.update(|cx| {
                let now = crate::state::config(cx)
                    .read(cx)
                    .get()
                    .wallpaper
                    .video
                    .clone();
                if settings_changed(&checked, &now) {
                    return Some(now);
                }
                let reason = match verdict {
                    Verdict::Convert => {
                        start_soon(path.clone(), false, 0, cx);
                        return None;
                    }
                    Verdict::Ready => error.clone(),
                    Verdict::Refuse(why) => why,
                };
                if cx.default_global::<Conversions>().tell(&path) {
                    refused(&path, reason, cx);
                }
                None
            });
            match again {
                Some(now) => checked = now,
                None => break,
            }
        }
    })
    .detach();
}

/// Converts videos the desktop is showing when Auto or Studio wants another
/// codec. The clip keeps playing from its source until the copy is ready.
pub fn ensure_shown(cx: &mut App) {
    let cfg = crate::state::config(cx).read(cx).get();
    let video = cfg.wallpaper.video.clone();
    let paths: Vec<PathBuf> = wallpapers(&cfg.wallpaper, false)
        .into_iter()
        .filter(|p| mandara_media::is_video(p))
        .collect();
    let seen: Vec<ShownClip> = paths.iter().map(|p| shown_clip(p)).collect();
    let state = cx.default_global::<Conversions>();
    if state.ensured.as_ref().is_some_and(|(checked, codec, decode)| {
        checked == &seen && *codec == video.codec && *decode == video.decode
    }) {
        return;
    }
    state.ensured = Some((seen, video.codec, video.decode));
    if paths.is_empty() {
        return;
    }
    let task = cx.background_executor().spawn(async move {
        paths
            .into_iter()
            .filter(|p| matches!(verdict_for(p, &video), Verdict::Convert))
            .collect::<Vec<_>>()
    });
    cx.spawn(async move |cx| {
        let need = task.await;
        cx.update(|cx| {
            let used = in_use(cx);
            let video = crate::state::config(cx)
                .read(cx)
                .get()
                .wallpaper
                .video
                .clone();
            for path in need {
                if used.iter().any(|u| u == &path)
                    && !conversion_failed(cx, &path, video.codec, video.decode)
                {
                    start_soon(path, false, 0, cx);
                }
            }
        });
    })
    .detach();
}

/// Notices a wallpaper change that did not go through [`applied`], such as
/// the slideshow or Studio setting an image. Called before conversions of
/// the clips now on screen start.
pub fn note_wallpaper(cx: &mut App) {
    let path = crate::state::config(cx)
        .read(cx)
        .get()
        .wallpaper
        .path
        .clone();
    let state = cx.default_global::<Conversions>();
    if state.shown.as_ref() == Some(&path) {
        return;
    }
    state.shown = Some(path.clone());
    if let Some(path) = path {
        applied(&path, cx);
    }
}

/// `path` became the wallpaper (the config already holds it): a conversion
/// of anything no longer wanted is cancelled, and an earlier refusal is no
/// longer news.
pub fn applied(path: &Path, cx: &mut App) {
    let Some(state) = cx.try_global::<Conversions>() else {
        return;
    };
    if state
        .wanted
        .as_ref()
        .is_some_and(|(wanted, _)| wanted != path)
    {
        cx.global_mut::<Conversions>().wanted = None;
    }
    if cx
        .try_global::<Conversions>()
        .is_some_and(|state| {
            state
                .deferred
                .as_ref()
                .is_some_and(|(source, _)| source != path)
        })
    {
        cx.global_mut::<Conversions>().deferred = None;
    }
    let Some(state) = cx.try_global::<Conversions>() else {
        return;
    };
    if state.job.as_ref().is_none_or(|j| j.source == path)
        && state
            .pending
            .as_ref()
            .is_none_or(|pending| pending.source == path)
        && state.problem.is_none()
    {
        return;
    }
    let used = in_use(cx);
    let state = cx.global_mut::<Conversions>();
    state.problem = None;
    if let Some(pending) = state.pending.as_ref() {
        match after_choice((&pending.source, pending.apply), path, &used) {
            Then::Cancel => state.pending = None,
            Then::Unchoose => {
                if let Some(pending) = state.pending.as_mut() {
                    pending.apply = false;
                    pending.was = None;
                }
            }
            Then::Keep => {}
        }
    }
    match state
        .job
        .as_ref()
        .map(|j| after_choice((&j.source, j.apply), path, &used))
    {
        Some(Then::Cancel) => {
            if let Some(job) = state.job.take() {
                job.cancel.store(true, Ordering::Release);
            }
        }
        Some(Then::Unchoose) => {
            if let Some(job) = state.job.as_mut() {
                job.apply = false;
                job.was = None;
            }
        }
        Some(Then::Keep) | None => {}
    }
    next_waiting(cx);
}

/// Applies a conversion that finished while a newer request was pending,
/// once that request has been refused and the wallpaper is still the one
/// the finished clip expected.
fn reconsider_deferred(cx: &mut App) {
    let Some((source, was)) = cx.default_global::<Conversions>().deferred.take() else {
        return;
    };
    let now = crate::state::config(cx)
        .read(cx)
        .get()
        .wallpaper
        .path
        .clone();
    if now == was {
        finished(&source, true, cx);
    }
}

fn conversion_failed(
    cx: &App,
    path: &Path,
    codec: mandara_config::desktop::VideoCodec,
    decode: mandara_config::desktop::VideoDecode,
) -> bool {
    let clip = shown_clip(path);
    cx.try_global::<Conversions>().is_some_and(|state| {
        state
            .failed
            .iter()
            .any(|(failed, failed_codec, failed_decode)| {
                failed == &clip && *failed_codec == codec && *failed_decode == decode
            })
    })
}

fn remember_failure(
    state: &mut Conversions,
    clip: ShownClip,
    codec: mandara_config::desktop::VideoCodec,
    decode: mandara_config::desktop::VideoDecode,
) {
    state
        .failed
        .retain(|(failed, failed_codec, failed_decode)| {
            failed.path != clip.path || *failed_codec != codec || *failed_decode != decode
        });
    if state.failed.len() >= MAX_TOLD {
        state.failed.remove(0);
    }
    state.failed.push((clip, codec, decode));
}

/// A finished conversion becomes the wallpaper only while it is still the
/// latest choice. A newer request that is still being checked wins, even
/// when the current wallpaper has not changed yet.
fn conversion_applies(
    apply: bool,
    now: Option<&Path>,
    was: Option<&Path>,
    wanted: Option<&Path>,
    source: &Path,
) -> bool {
    apply && now == was && wanted.is_none_or(|path| path == source)
}

/// What becomes of the running conversion once `path` is the wallpaper.
#[derive(Debug, PartialEq, Eq)]
enum Then {
    Keep,
    /// Nothing shows its clip any more.
    Cancel,
    /// You chose its clip before, and another display, a variant or the
    /// slideshow still shows it: it converts on for them, rather than
    /// starting over, but no longer becomes the wallpaper.
    Unchoose,
}

/// [`Then`] for the running conversion (its clip, and whether you chose
/// it) once `path` is the wallpaper and `in_use` is what the config shows.
fn after_choice((clip, chosen): (&Path, bool), path: &Path, in_use: &[PathBuf]) -> Then {
    if clip == path {
        Then::Keep
    } else if !in_use.iter().any(|used| used == clip) {
        Then::Cancel
    } else if chosen {
        Then::Unchoose
    } else {
        Then::Keep
    }
}

/// Whether `source` is on screen now: the wallpaper a display shows (its
/// own, the light / dark one, or the main one).
fn on_screen(source: &Path, cx: &App) -> bool {
    let cfg = crate::state::config(cx).read(cx).get();
    shown_by(&cfg.wallpaper, cfg.theme.mode.is_dark(), source)
}

fn shown_by(w: &mandara_config::WallpaperConfig, dark: bool, source: &Path) -> bool {
    w.variants
        .monitors
        .keys()
        .map(|display| Some(display.as_str()))
        .chain([None])
        .any(|display| {
            mandara_config::desktop::effective_wallpaper(
                w.path.as_ref(),
                &w.variants,
                display,
                dark,
            )
            .as_deref()
                == Some(source)
        })
}

/// Starts converting `source` (`apply`: you chose it, so it becomes the
/// wallpaper when ready). Your choice replaces any other conversion; the
/// desktop's own request waits for the running one ([`plan`]).
/// Probes the target codec off the UI thread, then starts the conversion.
fn start_soon(source: PathBuf, apply: bool, request_token: u64, cx: &mut App) {
    let cfg = crate::state::config(cx).read(cx).get();
    let video = cfg.wallpaper.video.clone();
    let was = cfg.wallpaper.path.clone();
    let state = cx.default_global::<Conversions>();
    if let Some(pending) = state.pending.as_mut()
        && pending.source == source
    {
        if apply {
            pending.apply = true;
            pending.was = was;
            if request_token != 0 {
                pending.request_token = request_token;
            }
        }
        return;
    }
    if !apply && state.pending.is_some() {
        // Another clip is still being probed. Queue this one so the later
        // probe cannot replace the conversion already on its way.
        state.waiting.push(source);
        return;
    }
    if let Some(previous) = state.pending.take()
        && previous.source != source
    {
        state.waiting.push(previous.source);
    }
    state.pending_token = state.pending_token.saturating_add(1);
    let token = state.pending_token;
    state.pending = Some(Pending {
        source: source.clone(),
        apply,
        was,
        token,
        request_token,
    });
    state.resolving = state.resolving.saturating_add(1);
    let probe = source.clone();
    let settings = video.clone();
    cx.spawn(async move |cx| {
        let checked = cx
            .background_executor()
            .spawn(async move {
                // The verdict that asked for this conversion may have used
                // settings that have since changed. Recheck under the
                // settings this start will use, and convert only if those
                // settings still need a copy.
                let verdict = verdict_for(&probe, &settings);
                let codec = matches!(verdict, Verdict::Convert)
                    .then(|| crate::wallpaper_playback::target_codec(&probe, &settings));
                (verdict, codec)
            })
            .await;
        cx.update(|cx| {
            let state = cx.default_global::<Conversions>();
            state.resolving = state.resolving.saturating_sub(1);
            let Some(pending) = state.pending.take_if(|pending| pending.token == token) else {
                if cx.default_global::<Conversions>().resolving == 0 {
                    next_waiting(cx);
                }
                return;
            };
            let video_now = crate::state::config(cx)
                .read(cx)
                .get()
                .wallpaper
                .video
                .clone();
            if settings_changed(&video, &video_now) {
                // Ready and Refuse belong to the settings this probe used.
                // A newer codec keeps the pending choice and checks again.
                start_soon(source, pending.apply, pending.request_token, cx);
                if cx.default_global::<Conversions>().resolving == 0 {
                    next_waiting(cx);
                }
                return;
            }
            match checked {
                (Verdict::Convert, Some(codec)) => start(
                    source,
                    pending.apply,
                    pending.was,
                    pending.request_token,
                    codec,
                    video,
                    cx,
                ),
                (Verdict::Ready, _) => {
                    ready_without_conversion(&source, pending.apply, pending.request_token, cx);
                }
                (Verdict::Refuse(why), _) => {
                    refuse_without_conversion(
                        &source,
                        pending.apply,
                        pending.request_token,
                        why,
                        cx,
                    );
                }
                (Verdict::Convert, None) => {}
            }
            if cx.default_global::<Conversions>().resolving == 0 {
                next_waiting(cx);
            }
        });
    })
    .detach();
}

/// The clip plays under the settings this start checked. A choice that
/// still owns the request becomes the wallpaper; a shown clip is asked to
/// open again.
fn ready_without_conversion(source: &Path, apply: bool, request_token: u64, cx: &mut App) {
    let owns = {
        let state = cx.default_global::<Conversions>();
        state.waiting.remove(source);
        let owns = apply
            && state.wanted.as_ref() == Some(&(source.to_path_buf(), request_token));
        if owns {
            state.deferred = None;
        }
        owns
    };
    if owns {
        crate::wallpaper::apply(source.to_path_buf(), cx);
    } else if !apply {
        crate::backdrop::retry(source, cx);
    }
}

/// The recheck refused the clip. A choice that still owns the request
/// stops waiting for it, and the refusal is shown once.
fn refuse_without_conversion(
    source: &Path,
    apply: bool,
    request_token: u64,
    why: String,
    cx: &mut App,
) {
    let (owns, tell) = {
        let state = cx.default_global::<Conversions>();
        state.waiting.remove(source);
        let owns = apply && state.wanted.as_ref() == Some(&(source.to_path_buf(), request_token));
        if owns {
            state.wanted = None;
        }
        (owns, state.tell(source))
    };
    if owns {
        reconsider_deferred(cx);
    }
    if tell {
        refused(source, why, cx);
    }
}

fn start(
    source: PathBuf,
    apply: bool,
    was: Option<PathBuf>,
    request_token: u64,
    want: mandara_media::hw::Codec,
    probed: mandara_config::desktop::WallpaperVideo,
    cx: &mut App,
) {
    let video_now = crate::state::config(cx)
        .read(cx)
        .get()
        .wallpaper
        .video
        .clone();
    if video_now.codec != probed.codec || video_now.decode != probed.decode {
        // The codec was chosen under settings that have since changed.
        start_soon(source, apply, request_token, cx);
        return;
    }
    let used = in_use(cx);
    let identity = shown_clip(&source);
    let state = cx.default_global::<Conversions>();
    let (apply, was, request_token) =
        inherit_choice(apply, was, request_token, state.job.as_ref(), &source);
    if let Some(job) = state.job.as_ref()
        && job.source == source
        && !same_conversion(job, &source, want, &identity)
    {
        // The running copy is for another codec, or for the file that
        // used to be at this path.
        job.cancel.store(true, Ordering::Release);
    }
    let running = state.job.as_ref().and_then(|j| {
        // A different codec or a replaced file is hidden, so the planner
        // can start its replacement. Another clip stays visible and waits
        // or replaces under the usual rules.
        if j.source == source && !same_conversion(j, &source, want, &identity) {
            None
        } else {
            Some((j.source.as_path(), j.apply))
        }
    });
    let plan = plan(running, &source, apply, &used);
    if !state.request(plan, &source, apply, was.clone(), request_token) {
        return;
    }
    state.generation += 1;
    let generation = state.generation;
    let cancel = Arc::new(AtomicBool::new(false));
    let codec = want;
    cx.global_mut::<Conversions>().job = Some(Job {
        source: source.clone(),
        codec,
        apply,
        was,
        generation,
        cancel: cancel.clone(),
        progress: None,
        identity,
        video_codec: video_now.codec,
        decode: video_now.decode,
        request_token,
    });
    let (tx, rx) = async_channel::bounded::<Msg>(CHANNEL);
    let worker = source.clone();
    let spawned = std::thread::Builder::new()
        .name("mandara-wp-convert".into())
        .spawn(move || {
            // A cancelled conversion is still stopping: wait for it, so only
            // one ffmpeg ever runs.
            let _one = ONE_AT_A_TIME
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner);
            let out = mandara_media::convert::cache_root()
                .and_then(|root| mandara_media::convert::converted_as(&worker, &root, codec));
            let result = match out {
                Some(out) => {
                    // What was last sent (`None`: nothing yet).
                    let mut last: Option<Option<f32>> = None;
                    video_convert::convert_as(
                        &worker,
                        &out,
                        match codec {
                            mandara_media::hw::Codec::Av1 => {
                                mandara_services::video_convert::TargetCodec::Av1
                            }
                            mandara_media::hw::Codec::Vp9 => {
                                mandara_services::video_convert::TargetCodec::Vp9
                            }
                            mandara_media::hw::Codec::H264 => {
                                mandara_services::video_convert::TargetCodec::H264
                            }
                        },
                        &cancel,
                        &mut |p| {
                            if worth_sending(last, p) {
                                last = Some(p);
                                let _ = tx.try_send(Msg::Progress(p));
                            }
                        },
                    )
                }
                None => Err(ConvertError::Failed(tf(
                    "{path} can't be read",
                    &[("path", &worker.display())],
                ))),
            };
            let _ = tx.send_blocking(Msg::Done(result));
        });
    if let Err(e) = spawned {
        cx.global_mut::<Conversions>().job = None;
        refused(&source, e.to_string(), cx);
        return;
    }
    notify(tf("Converting {name} for your wallpaper", &[("name", &name(&source))]), t("This clip is converted once with ffmpeg so your GPU can play it. Your wallpaper stays until it's ready.").to_string(), cx);
    cx.spawn(async move |cx| {
        while let Ok(msg) = rx.recv().await {
            let done = matches!(msg, Msg::Done(_));
            let source = source.clone();
            cx.update(|cx| on_msg(source, generation, msg, cx));
            if done {
                return;
            }
        }
        // The worker ended without an answer (it panicked): the job is over.
        cx.update(|cx| {
            let state = cx.global_mut::<Conversions>();
            if state.job.take_if(|j| j.generation == generation).is_some() {
                tracing::error!(
                    "wallpaper conversion of {} stopped without a result",
                    source.display()
                );
                next_waiting(cx);
            }
        });
    })
    .detach();
}

/// Whether progress `now` is worth a UI update after `last` was sent:
/// the first report, a change between known and unknown, or another whole
/// percent (what the picker shows).
fn worth_sending(last: Option<Option<f32>>, now: Option<f32>) -> bool {
    let percent = |f: f32| (f.clamp(0.0, 1.0) * PERCENT).round() as u32;
    match (last, now) {
        (None, _) => true,
        (Some(Some(a)), Some(b)) => percent(a) != percent(b),
        (Some(a), b) => a.is_some() != b.is_some(),
    }
}

fn on_msg(source: PathBuf, generation: u64, msg: Msg, cx: &mut App) {
    let state = cx.global_mut::<Conversions>();
    let current = state
        .job
        .as_ref()
        .is_some_and(|j| j.generation == generation);
    match msg {
        Msg::Progress(p) => {
            if let Some(job) = state.job.as_mut().filter(|_| current) {
                job.progress = p;
            }
        }
        Msg::Done(result) => {
            // Superseded: it was cancelled for another wallpaper.
            let Some(job) = state.job.take_if(|j| j.generation == generation) else {
                return;
            };
            match result {
                Ok(()) => {
                    let wanted = state.wanted.as_ref().map(|(path, _)| path.clone());
                    let now = crate::state::config(cx)
                        .read(cx)
                        .get()
                        .wallpaper
                        .path
                        .clone();
                    let newer = wanted.as_ref().is_some_and(|path| path != &source);
                    let apply = conversion_applies(
                        job.apply,
                        now.as_deref(),
                        job.was.as_deref(),
                        wanted.as_deref(),
                        &source,
                    );
                    if !apply && job.apply && newer && now == job.was {
                        // A newer choice is still being checked. Keep this
                        // finished clip so a refusal can still apply it.
                        cx.global_mut::<Conversions>().deferred =
                            Some((source.clone(), job.was.clone()));
                    } else if apply {
                        cx.global_mut::<Conversions>().deferred = None;
                    }
                    finished(&source, apply, cx);
                    let body = if apply || on_screen(&source, cx) {
                        t("It plays as your wallpaper now.")
                    } else {
                        t("Choose it again to make it your wallpaper.")
                    };
                    notify(
                        tf("{name} is ready", &[("name", &name(&source))]),
                        body.to_string(),
                        cx,
                    );
                }
                Err(ConvertError::Cancelled) => {}
                Err(e) => {
                    let state = cx.global_mut::<Conversions>();
                    state.tell(&source);
                    remember_failure(
                        state,
                        job.identity.clone(),
                        job.video_codec,
                        job.decode,
                    );
                    let retry = job.apply
                        && state.wanted.as_ref()
                            == Some(&(source.clone(), job.request_token));
                    if retry {
                        state.wanted = None;
                        reconsider_deferred(cx);
                    }
                    refused(&source, e.to_string(), cx);
                }
            }
            next_waiting(cx);
        }
    }
}

/// The converted copy of `source` is ready: forget what failed before it
/// existed, then show it.
fn finished(source: &Path, apply: bool, cx: &mut App) {
    // Its copy exists now: nothing waits to convert it again.
    let state = cx.default_global::<Conversions>();
    state.waiting.remove(source);
    state.failed.retain(|(clip, _, _)| clip.path != source);
    crate::wallpaper::forget_failures(source, cx);
    crate::backdrop::retry(source, cx);
    if apply {
        crate::wallpaper::apply(source.to_path_buf(), cx);
    }
    // Colours taken from the clip (it couldn't be read before).
    crate::state::sync_theme_from_config(cx);
    // The cache, with what is in use now (and the new copy) kept.
    let all = wallpapers(&crate::state::config(cx).read(cx).get().wallpaper, true);
    let keep: Vec<PathBuf> = all.into_iter().chain([source.to_path_buf()]).collect();
    cx.background_executor()
        .spawn(async move { prune(&keep) })
        .detach();
}

/// Keeps the converted clips under [`CACHE_BYTES`], least recently played
/// first ([`mandara_media::convert::touch`]), never removing the copies of
/// `keep`. Blocking.
fn prune(keep: &[PathBuf]) {
    let Some(dir) =
        mandara_media::convert::cache_root().map(|r| r.join(mandara_media::convert::CONVERTED_DIR))
    else {
        return;
    };
    let kept: Vec<PathBuf> = keep
        .iter()
        .flat_map(|p| mandara_media::convert::copies(p))
        .collect();
    prune_dir(&dir, CACHE_BYTES, &kept);
}

/// Removes the oldest files of `dir` (except `kept` and partial files)
/// until it holds at most `limit` bytes. A partial file older than any
/// conversion runs ([`video_convert::TIMEOUT`]) was left by a crash: it
/// always goes.
pub fn prune_dir(dir: &Path, limit: u64, kept: &[PathBuf]) {
    let Ok(entries) = std::fs::read_dir(dir) else {
        return;
    };
    let mut files: Vec<(std::time::SystemTime, u64, PathBuf)> = entries
        .flatten()
        .filter_map(|e| {
            let m = e.metadata().ok().filter(std::fs::Metadata::is_file)?;
            let (modified, path) = (m.modified().ok()?, e.path());
            if partial(&path)
                && modified
                    .elapsed()
                    .is_ok_and(|age| age > video_convert::TIMEOUT)
            {
                return std::fs::remove_file(&path)
                    .is_err()
                    .then_some((modified, m.len(), path));
            }
            Some((modified, m.len(), path))
        })
        .collect();
    let mut total: u64 = files.iter().map(|f| f.1).sum();
    files.sort();
    for (_, len, path) in files {
        if total <= limit {
            break;
        }
        if partial(&path) || kept.contains(&path) {
            continue;
        }
        if std::fs::remove_file(&path).is_ok() {
            total -= len;
        }
    }
}

/// A conversion's unfinished output ([`video_convert::partial`]).
fn partial(path: &Path) -> bool {
    path.file_name()
        .is_some_and(|n| n.to_string_lossy().ends_with(".part"))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn replacing_a_video_in_place_is_a_new_check() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("clip.mp4");
        std::fs::write(&path, b"one").unwrap();
        let first = shown_clip(&path);
        std::fs::write(&path, b"two-two").unwrap();
        assert_ne!(shown_clip(&path), first);
    }

    #[test]
    fn the_desktop_never_cancels_a_conversion_you_chose() {
        let (a, b) = (Path::new("/w/a.mp4"), Path::new("/w/b.mp4"));
        let none: &[PathBuf] = &[];
        assert_eq!(plan(None, a, false, none), Plan::Start);
        assert_eq!(plan(None, a, true, none), Plan::Start);
        assert_eq!(plan(Some((a, true)), a, false, none), Plan::Join);
        // A display failing to show `a` waits for your `b`, whoever ran first.
        assert_eq!(plan(Some((b, true)), a, false, none), Plan::Wait);
        assert_eq!(
            plan(Some((b, false)), a, false, none),
            Plan::Wait,
            "two displays don't cancel each other"
        );
        // Your choice replaces the running job; the desktop's goes back in line.
        assert_eq!(
            plan(Some((b, false)), a, true, none),
            Plan::Replace(Some(b.to_path_buf()))
        );
        assert_eq!(plan(Some((b, true)), a, true, none), Plan::Replace(None));
        // Your earlier choice goes back in line too while a display shows it.
        assert_eq!(
            plan(Some((b, true)), a, true, &[b.to_path_buf()]),
            Plan::Replace(Some(b.to_path_buf()))
        );
    }

    /// A clip of yours put back in line, then chosen again, leaves the line
    /// as it starts, so it isn't converted a second time after.
    #[test]
    fn a_clip_chosen_again_leaves_the_waiting_line() {
        let (a, b) = (Path::new("/w/a.mp4"), Path::new("/w/b.mp4"));
        let job = |source: &Path| Job {
            source: source.to_path_buf(),
            codec: mandara_media::Codec::Av1,
            apply: true,
            was: None,
            generation: 0,
            cancel: Arc::default(),
            progress: None,
            identity: shown_clip(source),
            video_codec: mandara_config::desktop::VideoCodec::Auto,
            decode: mandara_config::desktop::VideoDecode::Auto,
            request_token: 0,
        };
        let used = [b.to_path_buf()];
        let mut state = Conversions {
            job: Some(job(b)),
            ..Default::default()
        };
        // You choose `a`: `b`, which a display shows, goes back in line.
        let then = plan(Some((b, true)), a, true, &used);
        assert_eq!(then, Plan::Replace(Some(b.to_path_buf())));
        assert!(state.request(then, a, true, None, 0));
        state.job = Some(job(a));
        // You choose `b` again: it starts and leaves the line.
        let then = plan(Some((a, true)), b, true, &used);
        assert!(state.request(then, b, true, None, 0));
        assert_eq!(
            state.waiting.next(&used),
            None,
            "b doesn't convert again after"
        );
        // The desktop asking for it while `a` runs still waits in line.
        assert!(!state.request(Plan::Wait, b, false, None, 0));
        assert_eq!(state.waiting.next(&used), Some(b.to_path_buf()));
    }

    /// The slideshow's playlist counts as shown only while the slideshow
    /// plays it; the cache keeps its copies either way.
    #[test]
    fn a_playlist_the_slideshow_doesnt_play_shows_nothing() {
        use mandara_config::desktop::SlideshowSource;
        let clip = PathBuf::from("/w/clip.mp4");
        let mut w = mandara_config::WallpaperConfig {
            path: Some(PathBuf::from("/w/dunes.jpg")),
            ..Default::default()
        };
        w.slideshow.playlist = vec![clip.clone()];
        for (enabled, source, shown) in [
            (false, SlideshowSource::Playlist, false),
            (true, SlideshowSource::Folder, false),
            (true, SlideshowSource::Playlist, true),
        ] {
            w.slideshow.enabled = enabled;
            w.slideshow.source = source;
            let used = wallpapers(&w, false);
            assert_eq!(used.contains(&clip), shown, "{enabled} {source:?}");
            assert!(wallpapers(&w, true).contains(&clip), "the cache keeps it");
            // Your conversion of it stops once you choose another wallpaper
            // and the slideshow doesn't play it.
            let then = if shown { Then::Unchoose } else { Then::Cancel };
            assert_eq!(
                after_choice((&clip, true), Path::new("/w/dunes.jpg"), &used),
                then
            );
        }
    }

    /// Choosing a wallpaper replaces your earlier choice, but a clip the
    /// desktop still shows elsewhere keeps converting instead of starting
    /// over; one nothing shows any more stops.
    #[test]
    fn a_new_wallpaper_stops_only_conversions_no_longer_wanted() {
        let (old, clip, dunes) = (
            Path::new("/w/old.mp4"),
            Path::new("/w/clip.mp4"),
            Path::new("/w/dunes.jpg"),
        );
        // The config already holds dunes.jpg: the clip it replaced is gone.
        let used = [dunes.to_path_buf(), clip.to_path_buf()];
        assert_eq!(
            after_choice((old, false), dunes, &used),
            Then::Cancel,
            "the replaced clip stops"
        );
        assert_eq!(
            after_choice((old, true), dunes, &used),
            Then::Cancel,
            "your earlier choice nothing else shows stops"
        );
        assert_eq!(
            after_choice((clip, false), dunes, &used),
            Then::Keep,
            "another display still shows it"
        );
        // You chose a clip another display also waits for, then chose
        // dunes.jpg: it converts on for that display, no longer as your pick.
        assert_eq!(after_choice((clip, true), dunes, &used), Then::Unchoose);
        assert_eq!(after_choice((dunes, true), dunes, &used), Then::Keep);
    }

    /// An earlier conversion must not apply after a newer wallpaper was
    /// accepted, even if that newer clip is still being checked.
    #[test]
    fn a_newer_wallpaper_request_owns_the_apply() {
        let earlier = Path::new("/w/a.mp4");
        let newer = Path::new("/w/b.mp4");
        let was = Path::new("/w/now.jpg");
        assert!(conversion_applies(
            true,
            Some(was),
            Some(was),
            Some(earlier),
            earlier
        ));
        assert!(!conversion_applies(
            true,
            Some(was),
            Some(was),
            Some(newer),
            earlier
        ));
        assert!(conversion_applies(true, Some(was), Some(was), None, earlier));
        assert!(!conversion_applies(
            true,
            Some(newer),
            Some(was),
            Some(earlier),
            earlier
        ));
    }

    /// An older probe that joins must keep the token it captured. A newer
    /// request for the same clip takes the job only when that request joins.
    #[test]
    fn a_joining_probe_keeps_the_token_it_captured() {
        let clip = Path::new("/w/clip.mp4");
        let mut state = Conversions {
            job: Some(Job {
                source: clip.to_path_buf(),
                codec: mandara_media::Codec::Av1,
                apply: true,
                was: None,
                generation: 0,
                cancel: Arc::default(),
                progress: None,
                identity: shown_clip(clip),
                video_codec: mandara_config::desktop::VideoCodec::Auto,
                decode: mandara_config::desktop::VideoDecode::Auto,
                request_token: 1,
            }),
            wanted: Some((clip.to_path_buf(), 2)),
            ..Default::default()
        };
        assert!(!state.request(Plan::Join, clip, true, None, 1));
        assert_eq!(
            state.job.as_ref().map(|job| job.request_token),
            Some(1),
            "the older probe must not take the newer request's token"
        );
        assert!(!state.request(Plan::Join, clip, true, None, 2));
        assert_eq!(
            state.job.as_ref().map(|job| job.request_token),
            Some(2),
            "the newer request transfers its own token when it joins"
        );
        assert!(!state.request(Plan::Join, clip, false, None, 0));
        assert_eq!(
            state.job.as_ref().map(|job| job.request_token),
            Some(2),
            "the desktop joining must not clear the owning request"
        );
    }

    /// A background retarget keeps the choice that owns the running clip.
    /// A new choice supplies its own wallpaper and token.
    #[test]
    fn a_background_retarget_keeps_the_chosen_request() {
        let clip = Path::new("/w/clip.mp4");
        let job = Job {
            source: clip.to_path_buf(),
            codec: mandara_media::Codec::H264,
            apply: true,
            was: Some(PathBuf::from("/w/old.jpg")),
            generation: 0,
            cancel: Arc::default(),
            progress: None,
            identity: shown_clip(clip),
            video_codec: mandara_config::desktop::VideoCodec::Auto,
            decode: mandara_config::desktop::VideoDecode::Auto,
            request_token: 4,
        };
        assert_eq!(
            inherit_choice(false, Some(PathBuf::from("/w/now.jpg")), 0, Some(&job), clip),
            (true, Some(PathBuf::from("/w/old.jpg")), 4)
        );
        assert_eq!(
            inherit_choice(true, Some(PathBuf::from("/w/now.jpg")), 9, Some(&job), clip),
            (true, Some(PathBuf::from("/w/now.jpg")), 9)
        );
        assert_eq!(
            inherit_choice(
                false,
                None,
                0,
                Some(&job),
                Path::new("/w/other.mp4")
            ),
            (false, None, 0)
        );
    }

    /// A replaced file is a new conversion even when the path and codec match.
    #[test]
    fn a_replaced_file_does_not_join_the_old_conversion() {
        let clip = Path::new("/w/clip.mp4");
        let job = Job {
            source: clip.to_path_buf(),
            codec: mandara_media::Codec::H264,
            apply: false,
            was: None,
            generation: 0,
            cancel: Arc::default(),
            progress: None,
            identity: ShownClip {
                path: clip.to_path_buf(),
                len: 10,
                modified: 1,
            },
            video_codec: mandara_config::desktop::VideoCodec::Auto,
            decode: mandara_config::desktop::VideoDecode::Auto,
            request_token: 0,
        };
        let same = ShownClip {
            path: clip.to_path_buf(),
            len: 10,
            modified: 1,
        };
        let replaced = ShownClip {
            path: clip.to_path_buf(),
            len: 12,
            modified: 2,
        };
        assert!(same_conversion(
            &job,
            clip,
            mandara_media::Codec::H264,
            &same
        ));
        assert!(!same_conversion(
            &job,
            clip,
            mandara_media::Codec::H264,
            &replaced
        ));
        assert!(!same_conversion(
            &job,
            clip,
            mandara_media::Codec::Vp9,
            &same
        ));
    }

    /// A recheck that used the previous codec must not decide for the new one.
    #[test]
    fn a_codec_change_invalidates_the_recheck() {
        let av1 = mandara_config::desktop::WallpaperVideo {
            codec: mandara_config::desktop::VideoCodec::Av1,
            decode: mandara_config::desktop::VideoDecode::Auto,
            ..Default::default()
        };
        let vp9 = mandara_config::desktop::WallpaperVideo {
            codec: mandara_config::desktop::VideoCodec::Vp9,
            decode: mandara_config::desktop::VideoDecode::Auto,
            ..Default::default()
        };
        assert!(!settings_changed(&av1, &av1));
        assert!(settings_changed(&av1, &vp9));
        let hardware = mandara_config::desktop::WallpaperVideo {
            codec: mandara_config::desktop::VideoCodec::Av1,
            decode: mandara_config::desktop::VideoDecode::Hardware,
            ..Default::default()
        };
        assert!(settings_changed(&av1, &hardware));
    }

    /// A failed clip stays suppressed for the same file and settings.
    #[test]
    fn a_failed_clip_is_not_retried_by_another_success() {
        let mut state = Conversions::default();
        let clip = Path::new("/w/failed.mp4");
        let shown = shown_clip(clip);
        remember_failure(
            &mut state,
            shown.clone(),
            mandara_config::desktop::VideoCodec::Auto,
            mandara_config::desktop::VideoDecode::Auto,
        );
        assert!(state.failed.iter().any(|(failed, codec, decode)| {
            failed == &shown
                && *codec == mandara_config::desktop::VideoCodec::Auto
                && *decode == mandara_config::desktop::VideoDecode::Auto
        }));
    }

    /// The ready notice says a clip plays when a display shows it, also
    /// through its own wallpaper or the light / dark one.
    #[test]
    fn a_clip_a_display_shows_counts_as_on_screen() {
        let (clip, still) = (PathBuf::from("/w/clip.mp4"), PathBuf::from("/w/still.jpg"));
        let mut w = mandara_config::WallpaperConfig {
            path: Some(still.clone()),
            ..Default::default()
        };
        assert!(shown_by(&w, true, &still));
        assert!(!shown_by(&w, true, &clip));
        w.variants.monitors.insert("DP-1".into(), clip.clone());
        assert!(shown_by(&w, true, &clip), "one display's own");
        w.variants.monitors.clear();
        w.variants.dark = Some(clip.clone());
        assert!(shown_by(&w, true, &clip), "the dark one, while dark");
        assert!(!shown_by(&w, false, &clip), "not while light");
        w.slideshow.playlist.push(PathBuf::from("/w/later.mp4"));
        assert!(
            !shown_by(&w, false, Path::new("/w/later.mp4")),
            "a later slide isn't on screen yet"
        );
    }

    #[test]
    fn waiting_conversions_resume_only_while_in_use() {
        let mut w = Waiting::default();
        let (a, b, c) = (
            PathBuf::from("/w/a.mp4"),
            PathBuf::from("/w/b.mp4"),
            PathBuf::from("/w/c.mp4"),
        );
        w.push(a.clone());
        w.push(b.clone());
        w.push(a.clone());
        w.push(c.clone());
        // `a` was replaced since: skipped; `b` is still shown somewhere.
        assert_eq!(w.next(&[b.clone(), c.clone()]), Some(b));
        assert_eq!(w.next(&[]), None, "nothing left in use");
        for i in 0..MAX_WAITING + 4 {
            w.push(PathBuf::from(format!("/w/{i}.mp4")));
        }
        assert_eq!(w.0.len(), MAX_WAITING, "bounded");
        assert_eq!(w.0[0], PathBuf::from("/w/4.mp4"), "the oldest go first");
    }

    #[test]
    fn progress_updates_are_coalesced() {
        assert!(worth_sending(None, None), "the first report");
        assert!(worth_sending(None, Some(0.0)));
        assert!(
            !worth_sending(Some(Some(0.10)), Some(0.104)),
            "the same percent"
        );
        assert!(worth_sending(Some(Some(0.10)), Some(0.11)));
        assert!(worth_sending(Some(Some(0.98)), Some(1.0)), "the end");
        assert!(!worth_sending(Some(Some(1.0)), Some(1.0)));
        assert!(!worth_sending(Some(None), None));
        assert!(worth_sending(Some(None), Some(0.2)));
    }

    #[test]
    fn pruning_keeps_the_new_and_the_shown_clips() {
        let dir = tempfile::tempdir().unwrap();
        let file = |n: &str, len: usize, age: u64| {
            let p = dir.path().join(n);
            std::fs::write(&p, vec![0u8; len]).unwrap();
            let t = std::time::SystemTime::now() - std::time::Duration::from_secs(age);
            std::fs::File::options()
                .write(true)
                .open(&p)
                .unwrap()
                .set_modified(t)
                .unwrap();
            p
        };
        let shown = file("shown.webm", 40, 300);
        let old = file("old.webm", 40, 200);
        let part = file(".x.webm.part", 40, 400);
        let new = file("new.webm", 40, 0);
        prune_dir(dir.path(), 100, &[shown.clone(), new.clone()]);
        assert!(!old.exists(), "the oldest unused copy goes");
        assert!(shown.exists() && new.exists() && part.exists());
        // Under the limit nothing goes.
        prune_dir(dir.path(), 1000, &[]);
        assert!(shown.exists() && new.exists());
        // A partial copy older than any conversion was left by a crash: it
        // goes even under the limit, and a running one stays.
        let orphan = file(".y.webm.part", 40, video_convert::TIMEOUT.as_secs() + 60);
        prune_dir(dir.path(), 1000, &[]);
        assert!(!orphan.exists(), "an orphaned partial copy goes");
        assert!(part.exists() && shown.exists() && new.exists());
    }
}
