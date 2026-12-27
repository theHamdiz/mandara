//! How the desktop background places its image (`wallpaper.fill`) and how
//! a new image replaces the old one (`wallpaper.transition`).

use std::path::{Path, PathBuf};
use std::sync::Arc;

use gpui::{AnyElement, IntoElement, ObjectFit, ParentElement, Styled, StyledImage as _, div, img, px};
use mandara_config::desktop::{WallpaperFill, WallpaperTransition};
use mandara_media::picture::Rows;
use mandara_theme::Color;

/// Most tiles drawn for [`WallpaperFill::Tile`] (tiny images are scaled up
/// in whole steps until they fit the cap).
const MAX_TILES: u32 = 256;
/// Re-encode quality of prepared copies.
const JPEG_QUALITY: u8 = 92;

/// Prepares the image to draw for `fill` on an output of `w × h` physical
/// pixels: a cover-cropped copy (Cover), a fit-inside copy (Contain /
/// Stretch), a centre crop no larger than the output (Center) or the image
/// itself (Tile, downscaled to fit if larger). Video clips are prepared
/// from their first frame. Returns the file and its pixel size.
pub fn prepare(path: &Path, fill: WallpaperFill, w: u32, h: u32) -> Result<(PathBuf, (u32, u32)), String> {
    prepare_in(path, fill, w, h, &mandara_config::paths::cache_dir())
}

/// [`prepare`] with prepared copies stored under `cache`.
pub fn prepare_in(path: &Path, fill: WallpaperFill, w: u32, h: u32, cache: &Path) -> Result<(PathBuf, (u32, u32)), String> {
    // A video is prepared from its poster (first frame).
    let source = crate::wallpaper::still_in(path, cache)?;
    let path = source.as_path();
    let size = mandara_media::picture::dimensions(path).map_err(|e| format!("{}: {e}", path.display()))?;
    let Some(copy) = DisplayCopy::of(path, size, fill, (w, h), cache) else { return Ok((source, size)) };
    if !copy.file.exists() {
        let made = mandara_media::picture::shrunk(path, |_| (copy.region, copy.size)).map_err(|e| format!("{}: {e}", path.display()))?;
        crate::wallpaper::save_jpeg(&made, &copy.file, JPEG_QUALITY)?;
    }
    Ok((copy.file, copy.size))
}

/// The smaller copy kept of a picture larger than the output.
#[derive(Debug, Clone, PartialEq)]
pub(crate) struct DisplayCopy {
    pub file: PathBuf,
    /// The part of the picture it holds, and the size it holds it at.
    pub region: mandara_media::picture::Region,
    pub size: (u32, u32),
}

impl DisplayCopy {
    /// `None` when the picture (`iw × ih`) is shown as it is.
    pub(crate) fn of(path: &Path, (iw, ih): (u32, u32), fill: WallpaperFill, (w, h): (u32, u32), cache: &Path) -> Option<Self> {
        // Covering, a little larger than the output is close enough.
        let fits = if fill == WallpaperFill::Cover { iw <= w + w / 4 && ih <= h + h / 4 } else { iw <= w && ih <= h };
        if fits {
            return None;
        }
        let (region, size, tag) = match fill {
            WallpaperFill::Cover => (crate::wallpaper::cover_region((iw, ih), w, h), (w, h), format!("{w}x{h}")),
            WallpaperFill::Contain | WallpaperFill::Stretch | WallpaperFill::Tile => {
                let scale = (w as f32 / iw as f32).min(h as f32 / ih as f32);
                let (fw, fh) = (((iw as f32 * scale).round() as u32).max(1), ((ih as f32 * scale).round() as u32).max(1));
                ((0, 0, iw, ih), (fw, fh), format!("fit{fw}x{fh}"))
            }
            WallpaperFill::Center => {
                let (cw, ch) = (iw.min(w), ih.min(h));
                (((iw - cw) / 2, (ih - ch) / 2, cw, ch), (cw, ch), format!("center{cw}x{ch}"))
            }
        };
        Some(Self { file: cache.join("wallpapers").join(crate::wallpaper::cache_key(path, &tag)), region, size })
    }
}

/// The opaque RGBA pixels of a part of a canvas, as a picture to encode.
struct Window<'a> {
    data: &'a [u8],
    width: u32,
    at: (u32, u32),
    size: (u32, u32),
}

impl image::GenericImageView for Window<'_> {
    type Pixel = image::Rgb<u8>;

    fn dimensions(&self) -> (u32, u32) {
        self.size
    }

    fn get_pixel(&self, x: u32, y: u32) -> Self::Pixel {
        let i = ((self.at.1 + y) as usize * self.width as usize + (self.at.0 + x) as usize) * 4;
        image::Rgb([self.data[i], self.data[i + 1], self.data[i + 2]])
    }
}

/// `path` placed for `fill` on a canvas of `w × h` physical pixels
/// ([`crate::backdrop::paint::place`]), read straight onto it. A picture
/// larger than the output is shrunk on the way and its display copy, made
/// from the canvas, saved for the next time. Gives up once `stale` says so.
pub(crate) fn load(path: &Path, fill: WallpaperFill, size: (u32, u32), color: Color, cache: &Path, stale: &Arc<dyn Fn() -> bool + Send + Sync>) -> Result<crate::backdrop::paint::Background, String> {
    let source = crate::wallpaper::still_in(path, cache)?;
    let unread = |path: &Path, e: image::ImageError| format!("{}: {e}", path.display());
    let whole = mandara_media::picture::dimensions(&source).map_err(|e| unread(&source, e))?;
    let place = |file: &Path, whole, flat| {
        crate::backdrop::paint::place(whole, fill, size, color, flat, &mut |rgba| {
            let stale = stale.clone();
            Ok(Rows::open(file, rgba).map_err(|e| unread(file, e))?.unless(Box::new(move || stale())))
        })
    };
    let Some(copy) = DisplayCopy::of(&source, whole, fill, size, cache) else { return place(&source, whole, false) };
    if copy.file.exists() {
        match place(&copy.file, copy.size, false) {
            Ok(bg) => return Ok(bg),
            Err(e) if stale() => return Err(e),
            // A damaged copy is made again.
            Err(_) => {}
        }
    }
    if matches!(fill, WallpaperFill::Stretch | WallpaperFill::Tile) {
        // Not on the canvas at the copy's own size: the copy comes first.
        let made = Rows::open(&source, false).and_then(|rows| rows.into_fitted(copy.region, copy.size)).map_err(|e| unread(&source, e))?;
        crate::wallpaper::save_jpeg(&made, &copy.file, JPEG_QUALITY)?;
        drop(made);
        return place(&copy.file, copy.size, false);
    }
    let bg = place(&source, whole, true)?;
    let at = ((size.0 - copy.size.0) / 2, (size.1 - copy.size.1) / 2);
    let window = Window { data: bg.frame.data(), width: size.0, at, size: copy.size };
    if let Err(err) = crate::wallpaper::save_jpeg_view(&window, &copy.file, JPEG_QUALITY) {
        // Shown all the same; shrunk again next time.
        tracing::warn!("wallpaper copy: {err}");
    }
    Ok(bg)
}

/// The subject `mask` describes, cut out of `path` covering `size` as
/// [`load`] shows it.
pub(crate) fn cut_out(path: &Path, size: (u32, u32), color: Color, mask: &Path, cache: &Path) -> Result<Option<crate::backdrop::paint::CutSource>, String> {
    let source = crate::wallpaper::still_in(path, cache)?;
    let unread = |path: &Path, e: image::ImageError| format!("{}: {e}", path.display());
    let whole = mandara_media::picture::dimensions(&source).map_err(|e| unread(&source, e))?;
    let (file, whole) = match DisplayCopy::of(&source, whole, WallpaperFill::Cover, size, cache).filter(|c| c.file.exists()) {
        Some(copy) => (copy.file, copy.size),
        None => (source, whole),
    };
    let mut rows = Some(Rows::open(&file, false).map_err(|e| unread(&file, e))?);
    if rows.as_ref().is_some_and(Rows::opaque) {
        return crate::backdrop::paint::cut_reading(whole, size, mask, &mut |_| rows.take().ok_or_else(|| "read twice".to_string()));
    }
    drop(rows);
    let wanted: Arc<dyn Fn() -> bool + Send + Sync> = Arc::new(|| false);
    crate::backdrop::paint::cut_source(&load(path, WallpaperFill::Cover, size, color, cache, &wanted)?.frame, mask)
}

/// Tile grid `(columns, rows, tile scale)` covering `vw × vh` logical px
/// with tiles of `tw × th` logical px, at most [`MAX_TILES`] tiles.
pub fn tile_grid(vw: f32, vh: f32, tw: f32, th: f32) -> (u32, u32, f32) {
    let (tw, th) = (tw.max(1.0), th.max(1.0));
    let mut k = 1.0_f32;
    loop {
        let cols = (vw / (tw * k)).ceil().max(1.0) as u32;
        let rows = (vh / (th * k)).ceil().max(1.0) as u32;
        if cols * rows <= MAX_TILES {
            return (cols, rows, k);
        }
        k += 1.0;
    }
}

/// The background image layer for `fill` in a `vw × vh` logical viewport.
/// `size` is the prepared image's pixel size, `scale` the output scale.
pub fn layer(path: &Path, size: (u32, u32), fill: WallpaperFill, (vw, vh): (f32, f32), scale: f32) -> AnyElement {
    let natural = (size.0 as f32 / scale.max(f32::EPSILON), size.1 as f32 / scale.max(f32::EPSILON));
    let full = |fit: ObjectFit| img(path.to_path_buf()).absolute().left_0().top_0().w(px(vw)).h(px(vh)).object_fit(fit).into_any_element();
    match fill {
        WallpaperFill::Cover => full(ObjectFit::Cover),
        WallpaperFill::Contain => full(ObjectFit::Contain),
        WallpaperFill::Stretch => full(ObjectFit::Fill),
        WallpaperFill::Center => img(path.to_path_buf())
            .absolute()
            .left(px((vw - natural.0) / 2.0))
            .top(px((vh - natural.1) / 2.0))
            .w(px(natural.0))
            .h(px(natural.1))
            .object_fit(ObjectFit::Fill)
            .into_any_element(),
        WallpaperFill::Tile => {
            let (cols, rows, k) = tile_grid(vw, vh, natural.0, natural.1);
            let (tw, th) = (natural.0 * k, natural.1 * k);
            let mut grid = div().absolute().left_0().top_0().w(px(vw)).h(px(vh)).overflow_hidden();
            for r in 0..rows {
                for c in 0..cols {
                    grid = grid.child(img(path.to_path_buf()).absolute().left(px(c as f32 * tw)).top(px(r as f32 * th)).w(px(tw)).h(px(th)).object_fit(ObjectFit::Fill));
                }
            }
            grid.into_any_element()
        }
    }
}

/// The fill colour behind non-covering modes (`#rrggbb`; black if invalid).
pub fn fill_color(hex: &str) -> Color {
    Color::from_hex(hex.trim()).unwrap_or(Color::hex("#000000"))
}

/// Wraps the incoming layer for `transition` at eased progress `t`
/// (`0..=1`) in a `vw × vh` viewport; `rtl` wipes from the right.
pub fn reveal(layer: AnyElement, transition: WallpaperTransition, t: f32, (vw, vh): (f32, f32), rtl: bool) -> AnyElement {
    let t = t.clamp(0.0, 1.0);
    match transition {
        // The others are drawn by the transition shader
        // (`wallpaper_shader`); here (a lone layer) they fade.
        WallpaperTransition::Fade | WallpaperTransition::Ripple | WallpaperTransition::Tide | WallpaperTransition::Tear | WallpaperTransition::Glitch | WallpaperTransition::Shatter | WallpaperTransition::Dissolve | WallpaperTransition::Sketch => {
            div().absolute().inset_0().size_full().opacity(t).child(layer).into_any_element()
        }
        WallpaperTransition::None => layer,
        WallpaperTransition::Wipe => {
            let w = vw * t;
            let x = if rtl { vw - w } else { 0.0 };
            // A clip of growing width; the image inside stays put.
            div().absolute().top_0().left(px(x)).w(px(w)).h(px(vh)).overflow_hidden().child(div().absolute().top_0().left(px(-x)).w(px(vw)).h(px(vh)).child(layer)).into_any_element()
        }
        WallpaperTransition::Grow => {
            let (w, h) = (vw * t, vh * t);
            let (x, y) = ((vw - w) / 2.0, (vh - h) / 2.0);
            div().absolute().left(px(x)).top(px(y)).w(px(w)).h(px(h)).overflow_hidden().child(div().absolute().left(px(-x)).top(px(-y)).w(px(vw)).h(px(vh)).child(layer)).into_any_element()
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn tiles_cover_the_viewport_within_the_cap() {
        let (c, r, k) = tile_grid(2560.0, 1440.0, 256.0, 256.0);
        assert_eq!((c, r, k), (10, 6, 1.0));
        let (c, r, k) = tile_grid(2560.0, 1440.0, 8.0, 8.0);
        assert!(c * r <= MAX_TILES && k > 1.0);
        assert!(c as f32 * 8.0 * k >= 2560.0 && r as f32 * 8.0 * k >= 1440.0);
    }

    #[test]
    fn prepared_copies_match_the_fill_mode() {
        let dir = std::env::temp_dir().join(format!("mandara-fill-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let src = dir.join("big.png");
        image::RgbImage::from_pixel(400, 100, image::Rgb([10, 20, 30])).save(&src).unwrap();
        // Larger than a 200 × 200 output: fit keeps the 4:1 aspect.
        let cache = dir.join("cache");
        let (_, size) = prepare_in(&src, WallpaperFill::Contain, 200, 200, &cache).unwrap();
        assert_eq!(size, (200, 50));
        let (_, size) = prepare_in(&src, WallpaperFill::Center, 200, 200, &cache).unwrap();
        assert_eq!(size, (200, 100), "centre crop, never upscaled");
        let (out, size) = prepare_in(&src, WallpaperFill::Cover, 100, 100, &cache).unwrap();
        assert!(out.starts_with(&cache) && size == (100, 100));
        let (p, size) = prepare_in(&src, WallpaperFill::Tile, 800, 800, &cache).unwrap();
        assert_eq!((p, size), (src.clone(), (400, 100)), "small enough: drawn as is");
        assert_eq!(fill_color("nope"), Color::hex("#000000"));
        std::fs::remove_dir_all(dir).unwrap();
    }

    /// A picture larger than the output goes onto the canvas while it is
    /// read; the copy it leaves is the one made without a canvas, and
    /// loading that shows the same picture again.
    #[test]
    fn a_large_picture_is_shown_and_kept_in_one_pass() {
        let dir = std::env::temp_dir().join(format!("mandara-fill-load-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let pixel = |x: u32, y: u32| [(x / 2) as u8, (y * 2) as u8, 90, if x > 300 { 128 } else { 255 }];
        let (opaque, glass) = (dir.join("opaque.png"), dir.join("glass.png"));
        let rgba = image::RgbaImage::from_fn(400, 120, |x, y| image::Rgba(pixel(x, y)));
        rgba.save(&glass).unwrap();
        image::DynamicImage::ImageRgba8(rgba).to_rgb8().save(&opaque).unwrap();
        let wanted: Arc<dyn Fn() -> bool + Send + Sync> = Arc::new(|| false);
        let color = Color::hex("#102030");
        for src in [&opaque, &glass] {
            for fill in [WallpaperFill::Cover, WallpaperFill::Contain, WallpaperFill::Center, WallpaperFill::Stretch, WallpaperFill::Tile] {
                let (one, two) = (dir.join("one"), dir.join("two"));
                let size = (160, 90);
                let first = load(src, fill, size, color, &one, &wanted).unwrap();
                let (made, _) = prepare_in(src, fill, size.0, size.1, &two).unwrap();
                let kept = one.join("wallpapers").join(made.file_name().unwrap());
                assert!(std::fs::read(&kept).unwrap() == std::fs::read(&made).unwrap(), "{fill:?}: the same copy");
                let again = load(src, fill, size, color, &one, &wanted).unwrap();
                let far = first.frame.data().iter().zip(again.frame.data()).map(|(a, b)| a.abs_diff(*b)).max();
                assert!(far <= Some(12), "{fill:?}: {far:?} levels between the first and later times");
                // A copy that got damaged is replaced.
                std::fs::write(&kept, b"not a picture").unwrap();
                let third = load(src, fill, size, color, &one, &wanted).unwrap();
                assert!(third.frame.data() == first.frame.data(), "{fill:?}");
                assert!(std::fs::read(&kept).unwrap() == std::fs::read(&made).unwrap(), "{fill:?}: repaired");
                std::fs::remove_dir_all(&one).unwrap();
                std::fs::remove_dir_all(&two).unwrap();
            }
        }
        let gone: Arc<dyn Fn() -> bool + Send + Sync> = Arc::new(|| true);
        assert!(load(&opaque, WallpaperFill::Cover, (160, 90), color, &dir.join("one"), &gone).is_err(), "no longer wanted");
        assert!(!dir.join("one/wallpapers").exists(), "and leaves nothing behind");
        // Nor is a copy that is there made again for nobody.
        let file = |path: &Path| std::os::unix::fs::MetadataExt::ino(&std::fs::metadata(path).unwrap());
        for fill in [WallpaperFill::Cover, WallpaperFill::Stretch, WallpaperFill::Tile] {
            let one = dir.join("one");
            load(&opaque, fill, (160, 90), color, &one, &wanted).unwrap();
            let kept = std::fs::read_dir(one.join("wallpapers")).unwrap().next().unwrap().unwrap().path();
            let before = file(&kept);
            assert!(load(&opaque, fill, (160, 90), color, &one, &gone).is_err(), "{fill:?}");
            assert_eq!(file(&kept), before, "{fill:?}: the copy was written again");
            std::fs::remove_dir_all(&one).unwrap();
        }
        std::fs::remove_dir_all(dir).unwrap();
    }
}
