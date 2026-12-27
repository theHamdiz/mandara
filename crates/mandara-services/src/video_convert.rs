//! Converts a video the pure-Rust AV1 player can't decode (H.264, HEVC,
//! VP9 or VP8; MP4, MOV or WebM) into an AV1 WebM wallpaper clip with the
//! system's `ffmpeg`, which is optional: Mandara links no other decoder.
//!
//! One job runs at a time on the caller's thread (the shell gives it its
//! own): `ffmpeg` runs at a low priority in its own process group, its
//! progress is read from `-progress` lines, a cancel interrupts it, and the
//! partial file is removed whenever it doesn't finish. The copy keeps the
//! picture only (no sound), at most [`MAX_SIZE`] and [`MAX_FPS`].

use std::ffi::OsString;
use std::os::unix::process::CommandExt as _;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::atomic::AtomicBool;
use std::time::Duration;

use mandara_i18n::{t, tf};

/// The largest converted frame (1440p): bigger clips are scaled down, as
/// the login-screen guide recommends; smaller ones keep their size.
pub const MAX_SIZE: (u32, u32) = (2560, 1440);
/// The highest frame rate kept (a wallpaper draws at most 60).
pub const MAX_FPS: u32 = 60;
/// A conversion that takes longer than this is stopped.
pub const TIMEOUT: Duration = Duration::from_secs(2 * 60 * 60);
/// Finding the encoders or the clip's length takes far less.
const QUERY_TIMEOUT: Duration = Duration::from_secs(15);
/// `ffmpeg` runs below the desktop's priority.
const NICE: i32 = 10;
/// Most `ffmpeg -encoders` output read.
const MAX_LISTING: usize = 1024 * 1024;
/// Longest diagnostic kept for a failure message.
const MAX_REASON: usize = 400;
/// Longest `-progress` line kept while it is being read.
const MAX_PROGRESS_LINE: usize = 256;
/// The SVT-AV1 library logs its settings unless told to keep to errors.
const SVT_QUIET: (&str, &str) = ("SVT_LOG", "1");

/// The AV1 encoders `ffmpeg` may have, best first.
#[derive(Copy, Clone, Debug, PartialEq, Eq)]
pub enum Encoder {
    SvtAv1,
    Aom,
    Rav1e,
}

impl Encoder {
    pub const ALL: [Encoder; 3] = [Encoder::SvtAv1, Encoder::Aom, Encoder::Rav1e];

    /// `ffmpeg`'s name for it.
    pub fn name(self) -> &'static str {
        match self {
            Encoder::SvtAv1 => "libsvtav1",
            Encoder::Aom => "libaom-av1",
            Encoder::Rav1e => "librav1e",
        }
    }

    /// Its settings: a fast preset at a quality where a wallpaper loop
    /// looks clean and stays light to decode.
    fn settings(self) -> &'static [&'static str] {
        match self {
            Encoder::SvtAv1 => &["-preset", "8", "-crf", "34"],
            Encoder::Aom => &["-cpu-used", "6", "-row-mt", "1", "-crf", "34", "-b:v", "0"],
            Encoder::Rav1e => &["-speed", "8", "-qp", "100"],
        }
    }
}

/// Why a conversion did not produce a clip.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum ConvertError {
    /// `ffmpeg` is not installed.
    NoFfmpeg,
    /// `ffmpeg` has no AV1 encoder.
    NoEncoder,
    /// `ffmpeg` has no decoder for the clip's video (Fedora's `ffmpeg-free`
    /// leaves out HEVC, and H.264 but for OpenH264).
    NoDecoder,
    Cancelled,
    /// `ffmpeg` failed (its message, shortened).
    Failed(String),
}

impl std::fmt::Display for ConvertError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            ConvertError::NoFfmpeg => f.write_str(t("Install ffmpeg (with SVT-AV1 or libaom) and Mandara converts it for you, or convert it yourself: ffmpeg -i clip.mp4 -c:v libsvtav1 -crf 34 -an clip.webm")),
            ConvertError::NoEncoder => f.write_str(t("Your ffmpeg has no AV1 encoder: install one with SVT-AV1 or libaom, or convert the clip yourself: ffmpeg -i clip.mp4 -c:v libsvtav1 -crf 34 -an clip.webm")),
            ConvertError::NoDecoder => f.write_str(t("Your ffmpeg can't read this clip's video: some systems' ffmpeg leaves out H.264 and HEVC. Install the full ffmpeg (on Fedora, RPM Fusion's: sudo dnf swap ffmpeg-free ffmpeg --allowerasing), or convert the clip elsewhere: ffmpeg -i clip.mp4 -c:v libsvtav1 -crf 34 -an clip.webm")),
            ConvertError::Cancelled => f.write_str(t("The conversion was cancelled")),
            ConvertError::Failed(why) => f.write_str(&tf("ffmpeg could not convert it: {reason}", &[("reason", why)])),
        }
    }
}

/// `source` as ffmpeg must see it: absolute, so a file name with a colon
/// (`concat:…`, `http:…`) is never taken for a protocol, and the working
/// folder doesn't matter.
fn input(source: &Path) -> PathBuf {
    std::path::absolute(source).unwrap_or_else(|_| source.to_path_buf())
}

/// `ffmpeg` on `PATH`.
pub fn ffmpeg() -> Option<PathBuf> {
    crate::recording::backend::which("ffmpeg")
}

/// The AV1 encoders listed in `ffmpeg -encoders` output, best first.
pub fn parse_encoders(listing: &str) -> Vec<Encoder> {
    // Lines look like ` V....D libsvtav1   SVT-AV1 (...)`: flags, name, description.
    let names: Vec<&str> = listing
        .lines()
        .filter_map(|l| l.split_whitespace().nth(1))
        .collect();
    Encoder::ALL
        .into_iter()
        .filter(|e| names.contains(&e.name()))
        .collect()
}

/// Runs a short `ffmpeg` / `ffprobe` query and returns its output (at
/// most `limit` bytes), read into room for `expect` bytes made up front
/// (the exact size, when it is known, so a large output is read into one
/// buffer of its final size instead of one grown by doubling).
fn query(command: Command, limit: usize, expect: usize) -> Result<Vec<u8>, ConvertError> {
    let mut out = Vec::with_capacity(expect.min(limit));
    crate::app_themes::process::stream_native(
        command,
        &AtomicBool::new(false),
        QUERY_TIMEOUT,
        &mut |chunk| {
            anyhow::ensure!(
                chunk.len() <= limit.saturating_sub(out.len()),
                "more than {limit} bytes of output"
            );
            out.extend_from_slice(chunk);
            Ok(())
        },
    )
    .map_err(|e| ConvertError::Failed(shorten(&format!("{e:#}"))))?;
    Ok(out)
}

/// Whether `ffmpeg` can write `codec`. AV1 needs an AV1 encoder; H.264 and
/// VP9 need `libx264` or `libvpx-vp9`.
pub fn ready_for(codec: TargetCodec) -> Result<(), ConvertError> {
    match codec {
        TargetCodec::Av1 => tool().map(|_| ()),
        TargetCodec::H264 | TargetCodec::Vp9 => {
            let ffmpeg = ffmpeg().ok_or(ConvertError::NoFfmpeg)?;
            let mut list = Command::new(&ffmpeg);
            list.args(["-hide_banner", "-encoders"]);
            let listing = String::from_utf8_lossy(&query(list, MAX_LISTING, 0)?).into_owned();
            let need = if codec == TargetCodec::H264 {
                "libx264"
            } else {
                "libvpx-vp9"
            };
            if listing.split_whitespace().any(|word| word == need) {
                Ok(())
            } else {
                Err(ConvertError::Failed(need.to_string()))
            }
        }
    }
}

/// The `ffmpeg` to use and its best AV1 encoder.
pub fn tool() -> Result<(PathBuf, Encoder), ConvertError> {
    let ffmpeg = ffmpeg().ok_or(ConvertError::NoFfmpeg)?;
    let mut list = Command::new(&ffmpeg);
    list.args(["-hide_banner", "-encoders"]);
    let listing = query(list, MAX_LISTING, 0)?;
    let encoder = parse_encoders(&String::from_utf8_lossy(&listing))
        .into_iter()
        .next()
        .ok_or(ConvertError::NoEncoder)?;
    Ok((ffmpeg, encoder))
}

/// The first frame of `source` (a thumbnail for a video not converted
/// yet), scaled and cropped to fill exactly `width` × `height`, as 8-bit
/// RGB rows: the size drawn, whatever the clip's shape or bit depth, with
/// no image to encode or decode. Blocking.
pub fn frame(source: &Path, size: (u32, u32)) -> Result<Vec<u8>, ConvertError> {
    frame_within(source, size, size)
}

/// [`frame`] scaled and cropped to fill `fill`, of which only the middle
/// `width` × `height` (no larger) comes out: the part of that framing
/// drawn, exactly as cropping [`frame`]`(source, fill)` would give it
/// (both crops are ffmpeg's), with no larger frame read.
pub fn frame_within(
    source: &Path,
    fill: (u32, u32),
    (width, height): (u32, u32),
) -> Result<Vec<u8>, ConvertError> {
    let ffmpeg = ffmpeg().ok_or(ConvertError::NoFfmpeg)?;
    let (fw, fh) = (fill.0.max(width), fill.1.max(height));
    let size = width as usize * height as usize * 3;
    // The middle of the fill, at whole pixels, cut once in RGB (a cut of
    // the subsampled picture could only start at an even pixel).
    let middle = if (fw, fh) == (width, height) {
        String::new()
    } else {
        format!(
            ",format=rgb24,crop={width}:{height}:{}:{}",
            (fw - width) / 2,
            (fh - height) / 2
        )
    };
    let mut grab = Command::new(ffmpeg);
    grab.args(["-nostdin", "-hide_banner", "-loglevel", "error", "-i"])
        .arg(input(source))
        .args([
            "-map",
            "0:V:0",
            "-frames:v",
            "1",
            "-an",
            "-sn",
            "-dn",
            "-vf",
        ])
        .arg(format!(
            "scale=w={fw}:h={fh}:force_original_aspect_ratio=increase,crop={fw}:{fh}{middle}"
        ))
        .args(["-pix_fmt", "rgb24", "-f", "rawvideo", "pipe:1"]);
    let rgb = query(grab, size, size)?;
    if rgb.len() == size {
        Ok(rgb)
    } else {
        Err(ConvertError::Failed(t("ffmpeg wrote nothing").to_string()))
    }
}

/// Codec a conversion writes.
#[derive(Copy, Clone, Debug, PartialEq, Eq)]
pub enum TargetCodec {
    Av1,
    Vp9,
    H264,
}

/// Threads for reading and for writing a clip. More of them hold more
/// pictures at once without finishing any sooner.
const MAX_THREADS: usize = 16;

fn threads() -> usize {
    std::thread::available_parallelism().map_or(1, |n| n.get()).min(MAX_THREADS)
}

/// The `ffmpeg` arguments that convert `source` into `out` (a WebM).
pub fn args(source: &Path, out: &Path, encoder: Encoder) -> Vec<OsString> {
    args_as(source, out, TargetCodec::Av1, Some(encoder))
}

/// [`args`] for `codec`. AV1 uses `encoder`; H.264 and VP9 use ffmpeg's
/// `libx264` / `libvpx-vp9`.
pub fn args_as(
    source: &Path,
    out: &Path,
    codec: TargetCodec,
    encoder: Option<Encoder>,
) -> Vec<OsString> {
    // Fit inside MAX_SIZE without enlarging, keep the shape, even sides
    // (4:2:0), 8-bit 4:2:0 (cheapest to decode).
    let (w, h) = MAX_SIZE;
    let scale = format!(
        "scale=w=min(iw\\,{w}):h=min(ih\\,{h}):force_original_aspect_ratio=decrease:force_divisible_by=2,format=yuv420p"
    );
    let mut v: Vec<OsString> = [
        "-nostdin",
        "-hide_banner",
        "-loglevel",
        "error",
        "-nostats",
        "-progress",
        "pipe:1",
        "-y",
    ]
    .into_iter()
    .map(OsString::from)
    .collect();
    // For reading the clip, and below for writing the copy.
    let threads = ["-threads".into(), threads().to_string().into()];
    v.extend(threads.clone());
    v.push("-i".into());
    v.push(source.into());
    for a in [
        "-map",
        "0:V:0",
        "-an",
        "-sn",
        "-dn",
        "-map_metadata",
        "-1",
        "-vf",
    ] {
        v.push(a.into());
    }
    v.push(scale.into());
    v.extend(threads);
    v.push("-fpsmax".into());
    v.push(MAX_FPS.to_string().into());
    v.push("-c:v".into());
    match codec {
        TargetCodec::Av1 => {
            let encoder = encoder.unwrap_or(Encoder::SvtAv1);
            v.push(encoder.name().into());
            v.extend(encoder.settings().iter().map(OsString::from));
            v.extend(["-f", "webm"].into_iter().map(OsString::from));
        }
        TargetCodec::Vp9 => {
            v.extend(
                [
                    "libvpx-vp9",
                    "-crf",
                    "32",
                    "-b:v",
                    "0",
                    "-row-mt",
                    "1",
                    "-f",
                    "webm",
                ]
                .into_iter()
                .map(OsString::from),
            );
        }
        TargetCodec::H264 => {
            v.extend(
                [
                    "libx264", "-preset", "veryfast", "-crf", "23", "-pix_fmt", "yuv420p", "-f",
                    "mp4",
                ]
                .into_iter()
                .map(OsString::from),
            );
        }
    }
    v.push(out.into());
    v
}

/// The clip's length, from `ffprobe` when it is installed (progress is
/// shown without a percentage otherwise).
pub fn duration(source: &Path) -> Option<Duration> {
    let ffprobe = crate::recording::backend::which("ffprobe")?;
    let mut probe = Command::new(ffprobe);
    probe
        .args([
            "-v",
            "error",
            "-show_entries",
            "format=duration",
            "-of",
            "default=noprint_wrappers=1:nokey=1",
        ])
        .arg(input(source));
    let out = query(probe, MAX_REASON, 0).ok()?;
    parse_seconds(String::from_utf8_lossy(&out).trim())
}

fn parse_seconds(s: &str) -> Option<Duration> {
    s.parse::<f64>()
        .ok()
        .filter(|v| v.is_finite() && *v > 0.0)
        .map(Duration::from_secs_f64)
}

/// Reads `ffmpeg -progress` output a chunk at a time: one partial line,
/// bounded, is kept between chunks.
#[derive(Default)]
pub struct ProgressReader {
    line: Vec<u8>,
}

impl ProgressReader {
    /// Feeds a chunk; `done` gets every position (time encoded so far).
    pub fn feed(&mut self, chunk: &[u8], mut done: impl FnMut(Duration)) {
        for &b in chunk {
            if b != b'\n' {
                if self.line.len() < MAX_PROGRESS_LINE {
                    self.line.push(b);
                }
                continue;
            }
            let line = String::from_utf8_lossy(&self.line);
            // `out_time_ms` is also microseconds (an old ffmpeg naming).
            if let Some(us) = line
                .strip_prefix("out_time_us=")
                .or_else(|| line.strip_prefix("out_time_ms="))
                .and_then(|v| v.trim().parse::<u64>().ok())
            {
                done(Duration::from_micros(us));
            }
            self.line.clear();
        }
    }
}

/// The share of `total` done at `at` (0–1).
pub fn fraction(at: Duration, total: Duration) -> f32 {
    if total.is_zero() {
        0.0
    } else {
        (at.as_secs_f64() / total.as_secs_f64()).clamp(0.0, 1.0) as f32
    }
}

fn shorten(s: &str) -> String {
    // The last lines say what went wrong.
    let s = s.trim();
    let tail: String = s
        .chars()
        .rev()
        .take(MAX_REASON)
        .collect::<Vec<_>>()
        .into_iter()
        .rev()
        .collect();
    if tail.len() < s.len() {
        format!("…{tail}")
    } else {
        tail
    }
}

/// The temporary file a conversion into `out` writes first.
pub fn partial(out: &Path) -> PathBuf {
    let mut name = OsString::from(".");
    name.push(out.file_name().unwrap_or_default());
    name.push(".part");
    out.with_file_name(name)
}

/// Moves the finished `part` to `out` durably: its data reaches the disk
/// before the name does, so a power cut never leaves a short clip that
/// looks done.
fn publish(part: &Path, out: &Path) -> std::io::Result<()> {
    std::fs::File::open(part)?.sync_all()?;
    std::fs::rename(part, out)?;
    // The rename itself (best effort: not every filesystem syncs folders).
    if let Some(dir) = out.parent() {
        let _ = std::fs::File::open(dir).and_then(|d| d.sync_all());
    }
    Ok(())
}

/// Converts `source` into `out` (blocking; a whole clip can take minutes):
/// `progress` gets the share done (`None` when the length is unknown) as
/// it moves; `cancel` stops it. `out` appears only when it is complete.
pub fn convert(
    source: &Path,
    out: &Path,
    cancel: &AtomicBool,
    progress: &mut dyn FnMut(Option<f32>),
) -> Result<(), ConvertError> {
    convert_as(source, out, TargetCodec::Av1, cancel, progress)
}

/// [`convert`] into `codec`.
pub fn convert_as(
    source: &Path,
    out: &Path,
    codec: TargetCodec,
    cancel: &AtomicBool,
    progress: &mut dyn FnMut(Option<f32>),
) -> Result<(), ConvertError> {
    if cancel.load(std::sync::atomic::Ordering::Acquire) {
        return Err(ConvertError::Cancelled);
    }
    ready_for(codec)?;
    let ffmpeg = ffmpeg().ok_or(ConvertError::NoFfmpeg)?;
    let encoder = if codec == TargetCodec::Av1 {
        Some(tool()?.1)
    } else {
        None
    };
    let source = &input(source);
    let total = duration(source);
    let dir = out.parent().unwrap_or(Path::new("."));
    std::fs::create_dir_all(dir)
        .map_err(|e| ConvertError::Failed(format!("{}: {e}", dir.display())))?;
    let part = partial(out);
    let _ = std::fs::remove_file(&part);
    let mut command = Command::new(ffmpeg);
    command
        .args(args_as(source, &part, codec, encoder))
        .env(SVT_QUIET.0, SVT_QUIET.1)
        .current_dir(dir);
    let parent = std::process::id();
    // SAFETY: setpriority and prctl/procctl are async-signal-safe and
    // allocate nothing; they run in the forked child before exec.
    unsafe {
        command.pre_exec(move || {
            libc::setpriority(libc::PRIO_PROCESS, 0, NICE);
            // A crashed shell leaves no ffmpeg behind.
            crate::renderer_worker::parent_death_signal(libc::SIGKILL, parent)
        });
    }
    progress(total.map(|_| 0.0));
    let mut reader = ProgressReader::default();
    let ran = crate::app_themes::process::stream_native(command, cancel, TIMEOUT, &mut |chunk| {
        reader.feed(chunk, |at| progress(total.map(|t| fraction(at, t))));
        Ok(())
    });
    let finished = match ran {
        Ok(_) if std::fs::metadata(&part).is_ok_and(|m| m.len() > 0) => {
            publish(&part, out).map_err(|e| ConvertError::Failed(format!("{}: {e}", out.display())))
        }
        Ok(_) => Err(ConvertError::Failed(t("ffmpeg wrote nothing").to_string())),
        Err(_) if cancel.load(std::sync::atomic::Ordering::Acquire) => Err(ConvertError::Cancelled),
        Err(e) => Err(failed(&format!("{e:#}"))),
    };
    if finished.is_err() {
        let _ = std::fs::remove_file(&part);
    }
    finished
}

/// What ffmpeg's failure `message` says: no decoder for the clip's video
/// (how ffmpeg 7 and later, and earlier releases, put it), or its own reason.
fn failed(message: &str) -> ConvertError {
    let no_decoder = message.contains("no decoder found for")
        || (message.contains("Decoder (codec") && message.contains("not found"));
    if no_decoder {
        ConvertError::NoDecoder
    } else {
        ConvertError::Failed(shorten(message))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A clip whose codec this ffmpeg can't decode (HEVC on Fedora's
    /// ffmpeg-free) says what to install, in either ffmpeg's words.
    #[test]
    fn a_missing_decoder_says_what_to_install() {
        for message in [
            "Decoding requested, but no decoder found for: hevc",
            "Decoder (codec hevc) not found for input stream #0:0",
        ] {
            assert_eq!(
                failed(&format!("ffmpeg exited with 1: {message}")),
                ConvertError::NoDecoder,
                "{message}"
            );
        }
        assert!(ConvertError::NoDecoder.to_string().contains("RPM Fusion"));
        assert_eq!(
            failed("Invalid data found when processing input"),
            ConvertError::Failed("Invalid data found when processing input".into())
        );
    }

    #[test]
    fn picks_the_best_av1_encoder_listed() {
        let listing = " V....D libx264              libx264 H.264\n V....D libaom-av1           libaom AV1 (codec av1)\n V..... libsvtav1            SVT-AV1\n A....D aac                  AAC\n";
        assert_eq!(parse_encoders(listing), [Encoder::SvtAv1, Encoder::Aom]);
        assert_eq!(
            parse_encoders(" V....D librav1e  rav1e\n"),
            [Encoder::Rav1e]
        );
        assert!(
            parse_encoders(" V....D libx264  x264\n V....D av1_nvenc  NVENC\n").is_empty(),
            "hardware-only AV1 isn't used"
        );
        assert!(parse_encoders("").is_empty());
    }

    #[test]
    fn arguments_keep_the_picture_only_and_bound_its_size() {
        let a: Vec<String> = args(
            Path::new("/w/in clip.mp4"),
            Path::new("/c/out.webm"),
            Encoder::SvtAv1,
        )
        .into_iter()
        .map(|s| s.into_string().unwrap())
        .collect();
        let at = |k: &str| {
            a.iter()
                .position(|x| x == k)
                .unwrap_or_else(|| panic!("{k} in {a:?}"))
        };
        assert_eq!(
            a[at("-i") + 1],
            "/w/in clip.mp4",
            "the path is one argument"
        );
        assert_eq!(a.last().unwrap(), "/c/out.webm");
        assert_eq!(a[at("-c:v") + 1], "libsvtav1");
        assert_eq!(a[at("-f") + 1], "webm");
        assert_eq!(a[at("-map") + 1], "0:V:0");
        for k in ["-an", "-sn", "-dn", "-nostdin"] {
            at(k);
        }
        let vf = &a[at("-vf") + 1];
        assert!(
            vf.contains("min(iw\\,2560)")
                && vf.contains("min(ih\\,1440)")
                && vf.contains("force_original_aspect_ratio=decrease"),
            "{vf}"
        );
        assert!(vf.ends_with("format=yuv420p"), "{vf}");
        assert_eq!(a[at("-fpsmax") + 1], "60");
        let threads: Vec<usize> = a.windows(2).filter(|w| w[0] == "-threads").map(|w| w[1].parse().unwrap()).collect();
        assert!(threads.len() == 2 && threads.iter().all(|n| (1..=MAX_THREADS).contains(n)), "{threads:?}");
        assert!(at("-threads") < at("-i"), "the first is for reading");
        assert!(at("-progress") < at("-i"), "global options come first");
        let aom: Vec<String> = args(Path::new("a"), Path::new("b"), Encoder::Aom)
            .into_iter()
            .map(|s| s.into_string().unwrap())
            .collect();
        assert!(
            aom.windows(2).any(|w| w == ["-c:v", "libaom-av1"])
                && aom.windows(2).any(|w| w == ["-b:v", "0"])
        );
    }

    #[test]
    fn progress_lines_are_read_across_chunks() {
        let mut r = ProgressReader::default();
        let mut seen = Vec::new();
        r.feed(b"frame=10\nout_time_us=150", |d| seen.push(d));
        assert!(seen.is_empty(), "a partial line waits for its end");
        r.feed(
            b"0000\nout_time_us=N/A\nout_time_ms=3000000\nprogress=continue\n",
            |d| seen.push(d),
        );
        assert_eq!(seen, [Duration::from_millis(1500), Duration::from_secs(3)]);
        // An endless line is bounded, not kept whole.
        r.feed(&vec![b'x'; 10_000], |_| {});
        assert!(r.line.len() <= MAX_PROGRESS_LINE);
        assert_eq!(
            fraction(Duration::from_secs(3), Duration::from_secs(6)),
            0.5
        );
        assert_eq!(
            fraction(Duration::from_secs(9), Duration::from_secs(6)),
            1.0
        );
        assert_eq!(fraction(Duration::from_secs(1), Duration::ZERO), 0.0);
        assert_eq!(parse_seconds("12.5"), Some(Duration::from_millis(12_500)));
        assert_eq!(parse_seconds("N/A"), None);
    }

    #[test]
    fn sources_reach_ffmpeg_as_absolute_paths() {
        // A relative name with a colon would otherwise be a protocol.
        let p = input(Path::new("concat:a.mp4|b.mp4"));
        assert!(
            p.is_absolute() && p.ends_with("concat:a.mp4|b.mp4"),
            "{p:?}"
        );
        assert_eq!(input(Path::new("/w/a.mp4")), Path::new("/w/a.mp4"));
    }

    #[test]
    fn finished_files_are_published_whole() {
        let dir = tempfile::tempdir().unwrap();
        let out = dir.path().join("a.webm");
        let part = partial(&out);
        std::fs::write(&part, b"clip").unwrap();
        publish(&part, &out).unwrap();
        assert_eq!(std::fs::read(&out).unwrap(), b"clip");
        assert!(!part.exists());
        assert!(publish(&part, &out).is_err(), "nothing to publish");
    }

    #[test]
    fn partial_files_are_hidden_beside_the_result() {
        assert_eq!(
            partial(Path::new("/c/videos/ab.webm")),
            Path::new("/c/videos/.ab.webm.part")
        );
        assert!(shorten(&"x".repeat(1000)).chars().count() <= MAX_REASON + 1);
        assert_eq!(shorten(" short \n"), "short");
    }

    /// Converts a real clip when ffmpeg with an AV1 encoder is installed
    /// A first frame is read into one buffer of exactly its size, never
    /// one grown by doubling (frames are made at picker sizes, up to
    /// several megabytes). Skipped without ffmpeg.
    #[test]
    fn a_frame_is_read_into_a_buffer_of_its_size() {
        let Some(ffmpeg) = ffmpeg() else {
            eprintln!("skipped: no ffmpeg");
            return;
        };
        let dir = tempfile::tempdir().unwrap();
        let src = dir.path().join("in.mp4");
        let made = Command::new(ffmpeg)
            .args([
                "-nostdin",
                "-loglevel",
                "error",
                "-f",
                "lavfi",
                "-i",
                "testsrc2=size=96x64:rate=10",
                "-t",
                "1",
                "-c:v",
                "mpeg4",
                "-y",
            ])
            .arg(&src)
            .status()
            .unwrap();
        assert!(made.success());
        // Larger than a pipe's buffer: read in many pieces.
        let rgb = frame(&src, (1000, 600)).unwrap();
        assert_eq!(rgb.len(), 1000 * 600 * 3);
        assert_eq!(rgb.capacity(), rgb.len());
        // Only the middle of a larger framing: that size, nothing more read,
        // and exactly the middle of the larger frame (odd margins too).
        let (fill, (w, h)) = ((1000, 600), (333, 597));
        let middle = frame_within(&src, fill, (w, h)).unwrap();
        assert_eq!(middle.len(), (w * h * 3) as usize);
        assert_eq!(middle.capacity(), middle.len());
        let (x, y) = ((fill.0 - w) / 2, (fill.1 - h) / 2);
        let row = |r: u32| (((y + r) * fill.0 + x) * 3) as usize;
        let cut: Vec<u8> = (0..h)
            .flat_map(|r| rgb[row(r)..row(r) + (w * 3) as usize].iter().copied())
            .collect();
        assert!(middle == cut, "the middle of the larger frame");
    }

    /// (skipped otherwise): a native MPEG-4 Part 2 MP4 becomes an AV1 WebM.
    #[test]
    fn converts_an_mp4_when_ffmpeg_is_installed() {
        let Ok((ffmpeg, _)) = tool() else {
            eprintln!("skipped: no ffmpeg with an AV1 encoder");
            return;
        };
        let dir = tempfile::tempdir().unwrap();
        let src = dir.path().join("in.mp4");
        let made = Command::new(ffmpeg)
            .args([
                "-nostdin",
                "-loglevel",
                "error",
                "-f",
                "lavfi",
                "-i",
                "testsrc2=size=96x64:rate=10",
                "-t",
                "1",
                "-c:v",
                "mpeg4",
                "-y",
            ])
            .arg(&src)
            .status()
            .unwrap();
        assert!(made.success());
        let out = dir.path().join("cache").join("out.webm");
        let mut seen = Vec::new();
        convert(&src, &out, &AtomicBool::new(false), &mut |p| seen.push(p)).unwrap();
        let bytes = std::fs::read(&out).unwrap();
        assert_eq!(&bytes[..4], [0x1A, 0x45, 0xDF, 0xA3], "a Matroska file");
        assert!(bytes.windows(5).any(|w| w == b"V_AV1"), "AV1 inside");
        assert!(!partial(&out).exists(), "no partial file left");
        assert!(!seen.is_empty());
        // A thumbnail frame of a clip not converted yet: the size drawn,
        // whatever the clip's shape, in 8-bit RGB.
        assert_eq!(frame(&src, (48, 30)).unwrap().len(), 48 * 30 * 3);
        assert_eq!(frame(&src, (30, 48)).unwrap().len(), 30 * 48 * 3);
        // Cancelled before it starts: nothing is written.
        let gone = dir.path().join("cache").join("gone.webm");
        assert_eq!(
            convert(&src, &gone, &AtomicBool::new(true), &mut |_| {}),
            Err(ConvertError::Cancelled)
        );
        assert!(!gone.exists() && !partial(&gone).exists());
        // Not a video: ffmpeg's reason comes back, and nothing is left.
        let junk = dir.path().join("junk.mp4");
        std::fs::write(&junk, b"not a video").unwrap();
        let bad = dir.path().join("cache").join("bad.webm");
        assert!(matches!(
            convert(&junk, &bad, &AtomicBool::new(false), &mut |_| {}),
            Err(ConvertError::Failed(_))
        ));
        assert!(!bad.exists() && !partial(&bad).exists());
    }
}
