//! Video wallpapers end to end, without a compositor: a tiny AV1 clip is
//! encoded in-test (rav1e), then listed, thumbnailed, given a poster and
//! prepared for every fill mode exactly as the picker and the desktop
//! background do it.

#[path = "../../mandara-media/examples/clipgen/mod.rs"]
mod clipgen;

use std::path::{Path, PathBuf};

use mandara_config::desktop::WallpaperFill;
use mandara_ui::wallpaper::{list, still_in, thumbnail_in};
use mandara_ui::wallpaper_fill::prepare_in;

/// Clip size: small enough to encode in a fraction of a second.
const CLIP: (u32, u32) = (192, 108);

fn clip(dir: &Path, name: &str) -> PathBuf {
    let path = dir.join(name);
    let webm = name.ends_with(".webm") || name.ends_with(".mkv");
    clipgen::write_clip(&path, &clipgen::ClipSpec { width: CLIP.0, height: CLIP.1, fps: 24, frames: 4, detail: 1, webm, speed: 10 }).unwrap();
    path
}

#[test]
fn the_library_lists_videos_with_images() {
    let dir = tempfile::tempdir().unwrap();
    let sub = dir.path().join("loops");
    std::fs::create_dir_all(&sub).unwrap();
    for name in ["b.jpg", "a.WEBM", "notes.txt", "clip.mp4", "e.MOV"] {
        std::fs::write(dir.path().join(name), b"x").unwrap();
    }
    std::fs::write(sub.join("c.ivf"), b"x").unwrap();
    std::fs::write(sub.join("d.mkv"), b"x").unwrap();
    let names: Vec<String> = list(dir.path()).iter().map(|p| p.file_name().unwrap().to_string_lossy().into_owned()).collect();
    assert_eq!(names, ["a.WEBM", "b.jpg", "c.ivf", "clip.mp4", "d.mkv", "e.MOV"], "MP4 and MOV are listed too: they are converted when chosen");
}

/// Setting a wallpaper checks it first: pictures and AV1 clips show at
/// once, other videos are converted when ffmpeg can, and anything else is
/// refused with a reason (never a silently unchanged desktop).
#[test]
fn setting_a_video_says_what_it_needs() {
    use mandara_config::desktop::{VideoCodec, WallpaperVideo};
    use mandara_services::video_convert::ConvertError;
    use mandara_ui::wallpaper_convert::{
        Verdict, in_rotation_with, shows_now, shows_now_with, verdict_with, verdict_with_video,
    };
    let dir = tempfile::tempdir().unwrap();
    let have = || Ok(());
    let picture = dir.path().join("dunes.png");
    image::RgbImage::new(4, 4).save(&picture).unwrap();
    let av1 = clip(dir.path(), "tide.webm");
    assert_eq!(verdict_with(&picture, have), Verdict::Ready);
    assert!(shows_now(&picture));
    let video = WallpaperVideo::default();
    assert!(
        in_rotation_with(&av1, &video),
        "an AV1 clip stays in the slideshow even when Auto wants another codec"
    );
    if shows_now(&av1) {
        assert_eq!(verdict_with(&av1, have), Verdict::Ready);
    } else {
        assert_eq!(verdict_with(&av1, have), Verdict::Convert);
    }
    // Auto may want another codec. The source still plays, so a missing
    // converter must not refuse the wallpaper.
    let other = WallpaperVideo {
        codec: VideoCodec::H264,
        ..WallpaperVideo::default()
    };
    assert!(
        in_rotation_with(&av1, &other),
        "an AV1 clip stays eligible when H.264 is requested"
    );
    assert!(
        !shows_now_with(&av1, &other),
        "an AV1 clip is not ready to show as H.264 before it is converted"
    );
    assert_eq!(verdict_with_video(&av1, &other, have), Verdict::Convert);
    assert_eq!(
        verdict_with_video(&av1, &other, || Err(ConvertError::NoFfmpeg)),
        Verdict::Ready,
        "an AV1 clip that still plays is not refused when H.264 conversion cannot run"
    );

    let mp4 = dir.path().join("beach.mp4");
    std::fs::write(&mp4, b"\0\0\0\x18ftypmp42").unwrap();
    assert!(!shows_now(&mp4), "a header-only MP4 is not ready to play");
    assert!(
        !in_rotation_with(&mp4, &video),
        "a clip that cannot play at all stays out of the slideshow"
    );
    if let Some(root) = mandara_media::convert::cache_root() {
        let copy = mandara_media::convert::converted_as(&mp4, &root, mandara_media::hw::Codec::Av1)
            .unwrap();
        std::fs::create_dir_all(copy.parent().unwrap()).unwrap();
        std::fs::copy(&av1, &copy).unwrap();
        assert!(
            in_rotation_with(&mp4, &other),
            "a clip whose cached copy still plays stays in the slideshow"
        );
        assert_eq!(
            mandara_ui::wallpaper_convert::playback_file(&mp4, &other),
            copy,
            "playback opens the cached copy when the source cannot play"
        );
        let _ = std::fs::remove_file(&copy);
    }
    assert_eq!(verdict_with(&mp4, have), Verdict::Convert);
    // Without ffmpeg (or an AV1 encoder) it is refused, saying how to fix it.
    for missing in [ConvertError::NoFfmpeg, ConvertError::NoEncoder] {
        let Verdict::Refuse(why) = verdict_with(&mp4, || Err(missing.clone())) else { panic!("{missing:?}: not refused") };
        assert!(why.contains("beach.mp4") && why.contains("ffmpeg"), "{why}");
    }
    // Damaged and missing files are refused without asking for ffmpeg.
    let bad = dir.path().join("bad.webm");
    std::fs::write(&bad, b"not a video").unwrap();
    let never = || -> Result<(), ConvertError> { panic!("ffmpeg isn't needed to refuse a damaged file") };
    assert!(matches!(verdict_with(&bad, never), Verdict::Refuse(why) if why.contains("bad.webm")));
    assert!(matches!(verdict_with(&dir.path().join("gone.mp4"), never), Verdict::Refuse(_)));
}

/// A video not converted yet still gets a picker thumbnail, from ffmpeg
/// (skipped when ffmpeg isn't installed).
#[test]
fn unconverted_videos_get_thumbnails_from_ffmpeg() {
    let Some(ffmpeg) = mandara_services::video_convert::ffmpeg() else {
        eprintln!("skipped: no ffmpeg");
        return;
    };
    let dir = tempfile::tempdir().unwrap();
    let mp4 = dir.path().join("beach.mp4");
    let made = std::process::Command::new(ffmpeg)
        .args(["-nostdin", "-loglevel", "error", "-f", "lavfi", "-i", "color=c=blue:size=96x64:rate=5", "-t", "1", "-c:v", "mpeg4", "-y"])
        .arg(&mp4)
        .status()
        .unwrap();
    assert!(made.success());
    let thumb = thumbnail_in(&mp4, &dir.path().join("cache")).unwrap();
    let px = image::open(&thumb).unwrap().to_rgb8().get_pixel(10, 10).0;
    assert!(px[2] > 150 && px[0] < 80, "the clip's blue frame, got {px:?}");
}

#[test]
fn thumbnails_and_posters_come_from_the_first_frame() {
    let dir = tempfile::tempdir().unwrap();
    let cache = dir.path().join("cache");
    for name in ["tide.webm", "tide.ivf"] {
        let video = clip(dir.path(), name);
        let thumb = thumbnail_in(&video, &cache).unwrap();
        assert!(thumb.starts_with(cache.join("thumbnails")), "{thumb:?}");
        let img = image::open(&thumb).unwrap();
        assert_eq!((img.width(), img.height()), (720, 450), "picker thumbnail size");
        // The generator's aurora is bluish at the top-left.
        let px = img.to_rgb8().get_pixel(2, 2).0;
        assert!(px[2] > px[0], "{name}: thumbnail shows the frame, got {px:?}");
        // Cached: the second call doesn't decode (same file, same mtime).
        let modified = std::fs::metadata(&thumb).unwrap().modified().unwrap();
        assert_eq!(thumbnail_in(&video, &cache).unwrap(), thumb);
        assert_eq!(std::fs::metadata(&thumb).unwrap().modified().unwrap(), modified);

        let poster = still_in(&video, &cache).unwrap();
        assert!(poster.starts_with(cache.join("posters")));
        assert_eq!(image::image_dimensions(&poster).unwrap(), CLIP, "poster at the clip's size");
    }
    // Images are their own still.
    let png = dir.path().join("p.png");
    image::RgbImage::new(4, 4).save(&png).unwrap();
    assert_eq!(still_in(&png, &cache).unwrap(), png);
}

#[test]
fn fill_copies_of_a_video_use_its_poster() {
    let dir = tempfile::tempdir().unwrap();
    let cache = dir.path().join("cache");
    let video = clip(dir.path(), "dunes.webm");
    for fill in [WallpaperFill::Cover, WallpaperFill::Contain, WallpaperFill::Stretch, WallpaperFill::Center, WallpaperFill::Tile] {
        let (file, size) = prepare_in(&video, fill, 1920, 1080, &cache).unwrap();
        assert!(!mandara_media::is_video(&file), "{fill:?}: a picture, not the clip");
        assert_eq!(image::image_dimensions(&file).unwrap(), size, "{fill:?}");
    }
    // Smaller than the output: the poster itself is drawn (scaled later).
    assert_eq!(prepare_in(&video, WallpaperFill::Cover, 1920, 1080, &cache).unwrap().1, CLIP);
}

#[test]
fn match_colors_reads_a_frame_of_the_clip() {
    let dir = tempfile::tempdir().unwrap();
    let video = clip(dir.path(), "colors.ivf");
    let seeds = mandara_theme::material::extract_seeds(&video, 4).unwrap();
    assert!(!seeds.is_empty(), "seed colours from a representative frame");
    // Not a video at all: a clear error, not a panic.
    let bad = dir.path().join("bad.webm");
    std::fs::write(&bad, b"not a clip").unwrap();
    assert!(mandara_theme::material::extract_seeds(&bad, 4).is_err());
}
