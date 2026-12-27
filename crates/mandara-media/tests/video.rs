//! End-to-end: encode tiny AV1 clips with rav1e, then demux + decode +
//! convert them with the pure-Rust pipeline (the greeter's player, the
//! desktop's frame stream and the stills).

#[path = "../examples/clipgen/mod.rs"]
mod clipgen;

use std::time::{Duration, Instant};

use mandara_media::av1::DecoderSettings;
use std::sync::Arc;
use std::sync::atomic::{AtomicUsize, Ordering};

use mandara_media::{
    Crop, Demuxer, FrameStream, PixelOrder, Player, PlayerEvent, PlayerOptions, StreamEvent,
    StreamOptions, Target, bench, first_frame, representative_frame,
};

/// The test player's frame type: the converted BGRA pixels themselves.
fn keep_bgra(px: Vec<u8>, _w: u32, _h: u32) -> Option<Vec<u8>> {
    Some(px)
}

fn clip(dir: &std::path::Path, name: &str, webm: bool, frames: u32) -> std::path::PathBuf {
    let path = dir.join(name);
    let spec = clipgen::ClipSpec {
        width: 160,
        height: 96,
        fps: 24,
        frames,
        detail: 1,
        webm,
        speed: 10,
    };
    clipgen::write_clip(&path, &spec).unwrap();
    path
}

#[test]
fn webm_and_ivf_decode_every_frame() {
    let dir = tempfile::tempdir().unwrap();
    for (name, webm) in [("a.webm", true), ("a.ivf", false)] {
        let path = clip(dir.path(), name, webm, 12);
        let d = Demuxer::open(&path).unwrap();
        let info = d.info();
        assert_eq!((info.width, info.height), (160, 96), "{name}");
        if !webm {
            assert!((info.fps - 24.0).abs() < 0.01);
        }
        assert!(
            info.duration
                .is_some_and(|d| (d.as_secs_f64() - 0.5).abs() < 0.01),
            "{name}: {:?}",
            info.duration
        );
        for lite in [false, true] {
            let r = bench(
                &path,
                DecoderSettings {
                    threads: 2,
                    lite,
                    ..DecoderSettings::default()
                },
                false,
                1000,
            )
            .unwrap();
            assert_eq!(r.frames, 12, "{name} lite={lite}");
            assert_eq!((r.width, r.height), (160, 96));
        }
    }
}

#[test]
fn decoded_colours_match_the_source() {
    let dir = tempfile::tempdir().unwrap();
    let path = clip(dir.path(), "c.ivf", false, 2);
    let mut demux = Demuxer::open(&path).unwrap();
    let mut dec = mandara_media::av1::Av1Decoder::new(DecoderSettings::default()).unwrap();
    let mut pics = Vec::new();
    while let Some(p) = demux.next_packet().unwrap() {
        pics.extend(dec.decode(&p.data, p.pts).unwrap());
    }
    pics.extend(dec.drain().unwrap());
    let (bgra, w, h) = pics[0].to_bgra(false).unwrap();
    assert_eq!((w, h), (160, 96));
    // The generator's frame 0 is a dark blue-teal aurora: blue dominates
    // red in the top-left corner and nothing is pure black or white.
    let px = &bgra[..4];
    assert!(px[0] > px[2], "top-left should be bluish, got BGRA {px:?}");
    let mean: f64 = bgra
        .as_chunks::<4>()
        .0
        .iter()
        .map(|p| (p[0] as f64 + p[1] as f64 + p[2] as f64) / 3.0)
        .sum::<f64>()
        / (w * h) as f64;
    assert!((20.0..200.0).contains(&mean), "mean {mean}");
}

#[test]
fn player_loops_with_monotonic_timestamps() {
    let dir = tempfile::tempdir().unwrap();
    let path = clip(dir.path(), "loop.webm", true, 6);
    // 6 frames at 24 fps = 250 ms; ask for at least 600 ms → 3 passes.
    let player = Player::spawn(
        PlayerOptions {
            path,
            target: (160, 96),
            lite: false,
            play_for: Some(Duration::from_millis(600)),
            queue: 3,
        },
        keep_bgra,
    );
    let deadline = Instant::now() + Duration::from_secs(20);
    let (mut frames, mut last, mut ended, mut info) = (0, None::<Duration>, false, false);
    while Instant::now() < deadline && !ended {
        match player.try_recv() {
            Some(PlayerEvent::Info(i)) => {
                info = true;
                assert_eq!(i.width, 160);
            }
            Some(PlayerEvent::Frame(f)) => {
                assert_eq!(f.image.len(), 160 * 96 * 4);
                if let Some(prev) = last {
                    assert!(
                        f.pts > prev,
                        "pts must increase across loops: {prev:?} → {:?}",
                        f.pts
                    );
                }
                last = Some(f.pts);
                frames += 1;
            }
            Some(PlayerEvent::End) => ended = true,
            Some(PlayerEvent::Error(e)) => panic!("{e}"),
            None => std::thread::sleep(Duration::from_millis(1)),
        }
    }
    assert!(info && ended, "info={info} ended={ended}");
    assert_eq!(frames, 18);
    assert!(last.unwrap() >= Duration::from_millis(700));
}

/// A WebM header with one video track of `codec` (sizes fit one byte).
fn webm_with_codec(codec: &str) -> Vec<u8> {
    fn el(id: &[u8], body: &[u8]) -> Vec<u8> {
        let mut v = id.to_vec();
        v.push(0x80 | u8::try_from(body.len()).unwrap());
        v.extend_from_slice(body);
        v
    }
    let entry = [
        el(&[0xD7], &[1]),
        el(&[0x83], &[1]),
        el(&[0x86], codec.as_bytes()),
    ]
    .concat();
    let mut file = el(&[0x1A, 0x45, 0xDF, 0xA3], &el(&[0x42, 0x82], b"webm"));
    file.extend_from_slice(&[
        0x18, 0x53, 0x80, 0x67, 0x01, 0xFF, 0xFF, 0xFF, 0xFF, 0xFF, 0xFF, 0xFF,
    ]);
    file.extend(el(&[0x16, 0x54, 0xAE, 0x6B], &el(&[0xAE], &entry)));
    file.extend(el(&[0x1F, 0x43, 0xB6, 0x75], &el(&[0xE7], &[0])));
    file
}

/// MP4s, and WebMs of another codec, play from their converted AV1 copy
/// once it exists; until then they say they need converting (not that
/// they are damaged), and a damaged file says so.
#[test]
fn videos_play_from_their_converted_copy() {
    use mandara_media::convert::{converted_in, probe_in};
    use mandara_media::{Probe, is_native_video, is_video};
    let dir = tempfile::tempdir().unwrap();
    let cache = dir.path().join("cache");
    let mp4 = dir.path().join("beach.mp4");
    std::fs::write(&mp4, b"\0\0\0\x18ftypmp42 not decoded here").unwrap();
    assert!(is_video(&mp4) && !is_native_video(&mp4));
    let e = Demuxer::open_in(&mp4, Some(&cache))
        .err()
        .expect("not converted yet");
    assert_eq!(e.kind(), std::io::ErrorKind::Unsupported, "{e}");
    assert!(matches!(
        probe_in(&mp4, Some(&cache)),
        Probe::NeedsConversion(_)
    ));
    assert!(matches!(probe_in(&mp4, None), Probe::NeedsConversion(_)));
    // The converted copy appears: the MP4's path opens it.
    let copy = converted_in(&mp4, &cache).unwrap();
    std::fs::create_dir_all(copy.parent().unwrap()).unwrap();
    std::fs::copy(clip(dir.path(), "made.webm", true, 3), &copy).unwrap();
    let d = Demuxer::open_in(&mp4, Some(&cache)).unwrap();
    assert_eq!((d.info().width, d.info().height), (160, 96));
    assert!(matches!(probe_in(&mp4, Some(&cache)), Probe::Playable(_)));
    // Playing it marks the copy as recently used.
    let old = std::time::SystemTime::now() - Duration::from_secs(3600);
    std::fs::File::options()
        .append(true)
        .open(&copy)
        .unwrap()
        .set_modified(old)
        .unwrap();
    mandara_media::convert::touch_in(&mp4, &cache);
    assert!(
        std::fs::metadata(&copy).unwrap().modified().unwrap() > old + Duration::from_secs(1800)
    );
    // A copy cut short (a crash while it was written) is removed, so the
    // clip is converted again instead of refused for good.
    std::fs::write(&copy, &std::fs::read(&copy).unwrap()[..20]).unwrap();
    assert!(matches!(
        probe_in(&mp4, Some(&cache)),
        Probe::NeedsConversion(_)
    ));
    // Without ffprobe a copy stays: the AV1 demuxer cannot tell a cut
    // WebM from an H.264 or VP9 copy that ffmpeg could still play.
    if mandara_media::hw::ffmpeg_tools().is_some() {
        assert!(!copy.exists(), "the damaged copy is gone");
    } else {
        assert!(copy.exists(), "without ffprobe the copy is kept");
    }
    // A VP9 WebM plays when ffmpeg can read it; otherwise it needs a copy.
    let vp9 = dir.path().join("sea.webm");
    std::fs::write(&vp9, webm_with_codec("V_VP9")).unwrap();
    if mandara_media::ffmpeg::can_decode(&vp9) {
        assert!(matches!(probe_in(&vp9, Some(&cache)), Probe::Playable(_)));
    } else {
        assert!(matches!(
            probe_in(&vp9, Some(&cache)),
            Probe::NeedsConversion(_)
        ));
    }
    let vp9_copy = converted_in(&vp9, &cache).unwrap();
    std::fs::write(&vp9_copy, b"\x1a\x45\xdf\xa3 cut").unwrap();
    let _ = probe_in(&vp9, Some(&cache));
    if mandara_media::hw::ffmpeg_tools().is_some() {
        assert!(!vp9_copy.exists() || mandara_media::ffmpeg::can_decode(&vp9));
    } else {
        assert!(vp9_copy.exists(), "without ffprobe the cut copy is kept");
    }
    // An H.264 copy is not AV1. Opening the source must leave that copy
    // in place so playback can keep using it.
    if let Some(h264) =
        mandara_media::convert::converted_as(&mp4, &cache, mandara_media::Codec::H264)
    {
        std::fs::create_dir_all(h264.parent().unwrap()).unwrap();
        let made = std::process::Command::new("ffmpeg")
            .args([
                "-nostdin",
                "-hide_banner",
                "-loglevel",
                "error",
                "-f",
                "lavfi",
                "-i",
                "color=c=black:s=160x96:d=0.2",
                "-c:v",
                "libx264",
                "-pix_fmt",
                "yuv420p",
                "-an",
            ])
            .arg(&h264)
            .status();
        if made.is_ok_and(|s| s.success()) && h264.is_file() {
            let _ = Demuxer::open_in(&mp4, Some(&cache));
            assert!(h264.is_file(), "an H.264 copy must not be deleted");
            // A newer H.264 copy must not hide the AV1 copy the decoder opens.
            let av1 = mandara_media::convert::converted_as(
                &mp4,
                &cache,
                mandara_media::Codec::Av1,
            )
            .unwrap();
            std::fs::copy(clip(dir.path(), "again.webm", true, 3), &av1).unwrap();
            let later = std::time::SystemTime::now() + Duration::from_secs(30);
            std::fs::File::options()
                .append(true)
                .open(&h264)
                .unwrap()
                .set_modified(later)
                .unwrap();
            assert_eq!(
                converted_in(&mp4, &cache).as_deref(),
                Some(av1.as_path()),
                "the AV1 copy wins over a newer H.264 copy"
            );
            let d = Demuxer::open_in(&mp4, Some(&cache)).unwrap();
            assert_eq!((d.info().width, d.info().height), (160, 96));
            let _ = std::fs::remove_file(&h264);
            let _ = std::fs::remove_file(&av1);
        }
    }
    // An edited source needs converting again.
    std::fs::write(&mp4, b"\0\0\0\x18ftypmp42 edited, longer").unwrap();
    assert!(matches!(
        probe_in(&mp4, Some(&cache)),
        Probe::NeedsConversion(_)
    ));
    // Damaged and missing files are not "needs converting".
    let bad = dir.path().join("bad.webm");
    std::fs::write(&bad, b"definitely not a video").unwrap();
    assert!(matches!(probe_in(&bad, Some(&cache)), Probe::Unreadable(_)));
    assert!(matches!(
        probe_in(&dir.path().join("gone.mp4"), Some(&cache)),
        Probe::Unreadable(_)
    ));
    // A native AV1 clip plays as it is.
    let av1 = clip(dir.path(), "tide.ivf", false, 2);
    assert!(matches!(probe_in(&av1, Some(&cache)), Probe::Playable(_)));
}

#[test]
fn broken_files_report_errors() {
    let dir = tempfile::tempdir().unwrap();
    let bad = dir.path().join("bad.webm");
    std::fs::write(&bad, b"definitely not a video").unwrap();
    assert!(Demuxer::open(&bad).is_err());
    let player = Player::spawn(
        PlayerOptions {
            path: bad,
            target: (1920, 1080),
            lite: false,
            play_for: None,
            queue: 2,
        },
        keep_bgra,
    );
    let deadline = Instant::now() + Duration::from_secs(5);
    loop {
        match player.try_recv() {
            Some(PlayerEvent::Error(_)) => break,
            Some(_) => panic!("expected an error"),
            None if Instant::now() > deadline => panic!("no error reported"),
            None => std::thread::sleep(Duration::from_millis(5)),
        }
    }
}

fn stream(path: std::path::PathBuf, notify: impl Fn() + Send + Sync + 'static) -> FrameStream {
    FrameStream::spawn(
        StreamOptions {
            path,
            threads: 2,
            frame_delay: 1,
            lite: false,
            queue: mandara_media::player::STREAM_QUEUE,
            ffmpeg: false,
            vaapi: false,
            choose: None,
        },
        notify,
    )
}

/// Waits for the next stream event (panics after `limit`).
fn next_event(s: &FrameStream, limit: Duration) -> StreamEvent {
    let deadline = Instant::now() + limit;
    loop {
        if let Some(ev) = s.try_recv() {
            return ev;
        }
        assert!(
            Instant::now() < deadline,
            "no stream event within {limit:?}"
        );
        std::thread::sleep(Duration::from_millis(1));
    }
}

#[test]
fn frame_stream_loops_seamlessly_with_wrapping_timestamps() {
    let dir = tempfile::tempdir().unwrap();
    // 6 frames at 24 fps: one pass is 250 ms.
    let path = clip(dir.path(), "wall.webm", true, 6);
    let s = stream(path, || {});
    let StreamEvent::Info(info) = next_event(&s, Duration::from_secs(20)) else {
        panic!("info first")
    };
    assert_eq!((info.width, info.height), (160, 96));
    let step = Duration::from_secs_f64(1.0 / 24.0);
    let mut pts = Vec::new();
    while pts.len() < 15 {
        match next_event(&s, Duration::from_secs(20)) {
            StreamEvent::Frame(f) => {
                assert_eq!((f.picture.width(), f.picture.height()), (160, 96));
                pts.push(f.pts);
            }
            StreamEvent::Error(e) => panic!("{e}"),
            StreamEvent::Info(_) => panic!("one info"),
        }
    }
    // Strictly increasing, evenly spaced — including across the loop seams
    // after frames 6 and 12 (no gap, no repeat).
    for w in pts.windows(2) {
        let d = w[1] - w[0];
        assert!(
            d.abs_diff(step) < Duration::from_millis(2),
            "step {d:?} between {:?} and {:?}",
            w[0],
            w[1]
        );
    }
    assert!(
        pts[6].abs_diff(step * 6) < Duration::from_millis(2),
        "second pass starts one clip later: {:?}",
        pts[6]
    );
}

/// A consumer that looks only when it is woken, and first asked before
/// anything was there, gets the clip's details and then its pictures. The
/// first picture must not wait behind details nobody was woken for.
fn frames_reach_a_sleeping_consumer(ffmpeg: bool) {
    let dir = tempfile::tempdir().unwrap();
    let path = clip(dir.path(), "wall.webm", true, 6);
    let (woken, wakes) = std::sync::mpsc::channel();
    let (asked, begin) = std::sync::mpsc::channel::<()>();
    let begin = std::sync::Mutex::new(begin);
    let s = FrameStream::spawn(
        StreamOptions {
            path,
            threads: 2,
            frame_delay: 1,
            lite: false,
            queue: mandara_media::player::STREAM_QUEUE,
            ffmpeg,
            vaapi: false,
            choose: Some(std::sync::Arc::new(move |path, _, _| {
                let _ = begin.lock().unwrap().recv();
                (path.to_path_buf(), ffmpeg, false)
            })),
        },
        move || {
            let _ = woken.send(());
        },
    );
    assert!(s.wake_on_next().is_none(), "nothing is there yet");
    asked.send(()).unwrap();
    let (mut details, mut frames) = (0, 0);
    while frames < 12 {
        wakes
            .recv_timeout(Duration::from_secs(20))
            .expect("woken for what is there");
        while let Some(event) = s.wake_on_next() {
            match event {
                StreamEvent::Info(_) => details += 1,
                StreamEvent::Frame(_) => frames += 1,
                StreamEvent::Error(e) => panic!("{e}"),
            }
        }
    }
    assert_eq!(details, 1);
}

#[test]
fn a_sleeping_consumer_is_woken_for_the_first_frame() {
    frames_reach_a_sleeping_consumer(false);
}

#[test]
fn a_sleeping_consumer_is_woken_for_ffmpegs_first_frame() {
    if std::process::Command::new("ffmpeg").arg("-version").output().is_ok() {
        frames_reach_a_sleeping_consumer(true);
    }
}

/// ffmpeg children of this test process, by PID.
fn ffmpeg_children() -> Vec<u32> {
    let me = std::process::id();
    let Ok(entries) = std::fs::read_dir("/proc") else {
        return Vec::new();
    };
    let mut pids = Vec::new();
    for entry in entries.flatten() {
        let name = entry.file_name();
        let Some(pid) = name.to_str().and_then(|s| s.parse::<u32>().ok()) else {
            continue;
        };
        let Ok(status) = std::fs::read_to_string(entry.path().join("status")) else {
            continue;
        };
        let mut ppid = None;
        let mut comm = None;
        for line in status.lines() {
            if let Some(rest) = line.strip_prefix("PPid:") {
                ppid = rest.trim().parse().ok();
            } else if let Some(rest) = line.strip_prefix("Name:") {
                comm = Some(rest.trim().to_string());
            }
        }
        if ppid == Some(me) && comm.as_deref() == Some("ffmpeg") {
            pids.push(pid);
        }
    }
    pids
}

#[test]
fn dropping_a_parked_ffmpeg_stream_kills_the_decoder() {
    if mandara_media::hw::ffmpeg_tools().is_none() {
        return;
    }
    let dir = tempfile::tempdir().unwrap();
    let path = clip(dir.path(), "ff.webm", true, 8);
    let before = ffmpeg_children();
    let s = FrameStream::spawn(
        StreamOptions {
            path,
            threads: 2,
            frame_delay: 1,
            lite: false,
            queue: mandara_media::player::STREAM_QUEUE,
            ffmpeg: true,
            vaapi: false,
            choose: None,
        },
        || {},
    );
    let deadline = Instant::now() + Duration::from_secs(10);
    while ffmpeg_children().iter().all(|pid| before.contains(pid)) {
        assert!(Instant::now() < deadline, "ffmpeg never started");
        assert!(
            !matches!(s.try_recv(), Some(StreamEvent::Error(_))),
            "ffmpeg stream failed"
        );
        std::thread::sleep(Duration::from_millis(10));
    }
    // Fill the queue so the decoder blocks on a read or a send.
    std::thread::sleep(Duration::from_millis(400));
    drop(s);
    let deadline = Instant::now() + Duration::from_secs(3);
    while ffmpeg_children().iter().any(|pid| !before.contains(pid)) {
        assert!(
            Instant::now() < deadline,
            "dropping the stream left ffmpeg running"
        );
        std::thread::sleep(Duration::from_millis(10));
    }
}

#[test]
fn frame_stream_parks_when_unread_and_wakes_on_request() {
    let dir = tempfile::tempdir().unwrap();
    let path = clip(dir.path(), "park.ivf", false, 8);
    let wakes = Arc::new(AtomicUsize::new(0));
    let w = wakes.clone();
    let s = stream(path, move || {
        w.fetch_add(1, Ordering::SeqCst);
    });
    // Unread, the decoder fills the queue and blocks.
    std::thread::sleep(Duration::from_millis(1500));
    let mut queued = 0;
    while let Some(ev) = s.try_recv() {
        if matches!(ev, StreamEvent::Frame(_)) {
            queued += 1;
        }
    }
    assert!(
        queued <= mandara_media::player::STREAM_QUEUE + 1,
        "a parked decoder runs at most a queue (plus the one blocked send) ahead, got {queued}"
    );
    assert_eq!(wakes.load(Ordering::SeqCst), 0, "nobody asked to be woken");
    // An empty queue + a request: either a picture is already there, or
    // the next one queued calls notify (exactly once) and is then readable.
    if s.wake_on_next().is_none() {
        let deadline = Instant::now() + Duration::from_secs(20);
        while wakes.load(Ordering::SeqCst) == 0 {
            assert!(Instant::now() < deadline, "notify never ran");
            std::thread::sleep(Duration::from_millis(1));
        }
        assert!(s.try_recv().is_some(), "woken for a queued picture");
        std::thread::sleep(Duration::from_millis(300));
        assert_eq!(wakes.load(Ordering::SeqCst), 1, "one request, one wake-up");
    }
}

#[test]
fn stills_come_from_real_frames() {
    let dir = tempfile::tempdir().unwrap();
    for (name, webm) in [("s.webm", true), ("s.ivf", false)] {
        let path = clip(dir.path(), name, webm, 12);
        let first = first_frame(&path).unwrap();
        assert_eq!(first.dimensions(), (160, 96));
        assert!(first.pixels().all(|p| p[3] == 255), "opaque");
        // The aurora's top-left is bluish (as in the colour test above).
        let p = first.get_pixel(0, 0);
        assert!(p[2] > p[0], "{name}: {p:?}");
        let mid = representative_frame(&path).unwrap();
        assert_eq!(mid.dimensions(), (160, 96));
    }
}

#[test]
fn region_conversion_of_a_decoded_picture_matches_the_full_frame() {
    let dir = tempfile::tempdir().unwrap();
    let path = clip(dir.path(), "r.ivf", false, 2);
    let mut demux = Demuxer::open(&path).unwrap();
    let mut dec = mandara_media::av1::Av1Decoder::new(DecoderSettings::default()).unwrap();
    let mut pics = Vec::new();
    while let Some(p) = demux.next_packet().unwrap() {
        pics.extend(dec.decode(&p.data, p.pts).unwrap());
    }
    pics.extend(dec.drain().unwrap());
    let (full, w, _) = pics[0].to_bgra(false).unwrap();
    // A centred 80 × 48 window, 1:1, into a padded buffer.
    let stride = 80 * 4 + 16;
    let mut data = vec![0u8; stride * 48];
    assert!(pics[0].convert_region(
        Crop {
            x: 40,
            y: 24,
            w: 80,
            h: 48
        },
        &mut Target {
            data: &mut data,
            width: 80,
            height: 48,
            stride,
            order: PixelOrder::Bgra
        },
        2
    ));
    for r in 0..48 {
        let src = &full[((24 + r) * w + 40) * 4..((24 + r) * w + 120) * 4];
        assert_eq!(&data[r * stride..r * stride + 320], src, "row {r}");
    }
}

#[test]
fn a_chosen_copy_is_the_file_the_stream_reports() {
    let dir = tempfile::tempdir().unwrap();
    let source = dir.path().join("source.webm");
    let copy = dir.path().join("copy.webm");
    let chosen = copy.clone();
    let stream = FrameStream::spawn(
        StreamOptions {
            path: source.clone(),
            threads: 2,
            frame_delay: 1,
            lite: false,
            queue: mandara_media::player::STREAM_QUEUE,
            ffmpeg: false,
            vaapi: false,
            choose: Some(Arc::new(move |_, _, _| (chosen.clone(), false, false))),
        },
        || {},
    );
    let deadline = Instant::now() + Duration::from_secs(5);
    loop {
        if stream.played() == copy {
            break;
        }
        assert!(Instant::now() < deadline, "choose never published the copy");
        std::thread::sleep(Duration::from_millis(5));
    }
    assert_ne!(stream.played(), source, "the opened copy is not the source path");
    assert!(matches!(next_event(&stream, Duration::from_secs(5)), StreamEvent::Error(_)));
}

#[test]
fn a_display_rotation_turns_the_picture() {
    let (w, h) = (4usize, 2usize);
    let mut yuv = vec![128u8; w * h + 2 * w.div_ceil(2) * h.div_ceil(2)];
    for (i, sample) in yuv.iter_mut().take(w * h).enumerate() {
        *sample = 16 + (i as u8) * 20;
    }
    let mut picture = mandara_media::Picture::from_yuv420(w, h, Duration::ZERO, yuv).unwrap();
    let flat = picture.to_rgba_image().unwrap();
    picture.set_rotation(90);
    assert_eq!((picture.width(), picture.height()), (h, w));
    let turned = picture.to_rgba_image().unwrap();
    assert_eq!(turned.dimensions(), (h as u32, w as u32));
    for y in 0..h as u32 {
        for x in 0..w as u32 {
            assert_eq!(turned.get_pixel(y, w as u32 - 1 - x), flat.get_pixel(x, y));
        }
    }
    let mut crop = vec![0u8; 4 * 4];
    let mut dst = Target {
        data: &mut crop,
        width: 1,
        height: 2,
        stride: 4,
        order: PixelOrder::Rgba,
    };
    assert!(picture.convert_region(
        Crop {
            x: 0,
            y: 0,
            w: 1,
            h: 2
        },
        &mut dst,
        1
    ));
    assert_eq!(&crop[..4], turned.get_pixel(0, 0).0.as_slice());
    assert_eq!(&crop[4..8], turned.get_pixel(0, 1).0.as_slice());
}

#[test]
fn a_rotated_clip_stands_upright() {
    let Some((ffmpeg, _)) = mandara_media::hw::ffmpeg_tools() else {
        return;
    };
    let dir = tempfile::tempdir().unwrap();
    let source = clip(dir.path(), "flat.webm", true, 3);
    let turned = dir.path().join("turned.webm");
    let made = std::process::Command::new(ffmpeg)
        .args(["-nostdin", "-hide_banner", "-loglevel", "error", "-display_rotation", "90", "-i"])
        .arg(&source)
        .args(["-c", "copy"])
        .arg(&turned)
        .status();
    if !made.is_ok_and(|status| status.success()) || !turned.is_file() {
        return;
    }
    let info = Demuxer::open_native(&turned).unwrap().info();
    assert_eq!((info.width, info.height, info.rotation), (96, 160, 90));
    let flat = first_frame(&source).unwrap();
    let upright = first_frame(&turned).unwrap();
    assert_eq!(flat.dimensions(), (160, 96));
    assert_eq!(upright.dimensions(), (96, 160));
    for y in 0..96 {
        for x in 0..160 {
            assert_eq!(upright.get_pixel(y, 160 - 1 - x), flat.get_pixel(x, y));
        }
    }
    let stream = FrameStream::spawn(
        StreamOptions {
            path: turned,
            threads: 2,
            frame_delay: 1,
            lite: false,
            queue: mandara_media::player::STREAM_QUEUE,
            ffmpeg: false,
            vaapi: false,
            choose: None,
        },
        || {},
    );
    let StreamEvent::Info(played) = next_event(&stream, Duration::from_secs(20)) else {
        panic!("info first")
    };
    assert_eq!((played.width, played.height), (96, 160));
    match next_event(&stream, Duration::from_secs(20)) {
        StreamEvent::Frame(frame) => {
            assert_eq!((frame.picture.width(), frame.picture.height()), (96, 160));
        }
        StreamEvent::Info(_) | StreamEvent::Error(_) => panic!("expected a frame"),
    }
}
