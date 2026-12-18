//! Explicit eviction for images GPUI loads from file paths.
//!
//! `img(path)` decodes through GPUI's asset cache, which keeps every decoded
//! `RenderImage` (full-resolution BGRA in RAM) until it is removed, and each
//! window's sprite atlas keeps the uploaded texture until the image is
//! dropped. A 2560×1440 @1.5× wallpaper is ~33 MB in each place, so every
//! wallpaper change, picker session or album leaked that much forever.
//! Views call these helpers once an image can no longer be on screen.

use std::path::Path;
use std::sync::Arc;

use gpui::{App, ImageSource, ImgResourceLoader, Resource, Window};

fn resource(path: &Path) -> Resource {
    Resource::Path(Arc::from(path))
}

/// `path` as the source of an `img`, and whether GPUI has it decoded, so
/// that an `img` of it paints this frame: until its load finishes an `img`
/// paints nothing, and a failed load never paints. Views that stand
/// something in for a picture until it shows ask this, not whether its
/// file exists. Never starts a decode (the `img` does).
pub fn picture(path: &Path, cx: &App) -> (ImageSource, bool) {
    let resource = resource(path);
    let loaded = matches!(cx.loaded_asset::<ImgResourceLoader>(&resource), Some(Ok(_)));
    (ImageSource::Resource(resource), loaded)
}

/// Drops `path`'s decoded image from GPUI's asset cache and its texture
/// from every window's atlas. Call it only for paths that were displayed
/// (the lookup would start a decode for an uncached path). Safe for images
/// still shown elsewhere: they are simply decoded again on their next use.
pub fn evict_path(path: &Path, window: &mut Window, cx: &mut App) {
    let resource = resource(path);
    if let Some(Ok(image)) = window.get_asset::<ImgResourceLoader>(&resource, cx) {
        cx.drop_image(image, Some(window));
    }
    cx.remove_asset::<ImgResourceLoader>(&resource);
}

/// Forgets `path`'s load if it failed (its file was missing or unreadable
/// then), so the next `img(path)` reads the file again. A loaded, pending
/// or never-started load is left alone: no decode starts, nothing shown is
/// dropped. Returns whether a failed load was forgotten.
pub fn forget_failed(path: &Path, cx: &mut App) -> bool {
    let resource = resource(path);
    let failed = matches!(cx.loaded_asset::<ImgResourceLoader>(&resource), Some(Err(_)));
    if failed {
        cx.remove_asset::<ImgResourceLoader>(&resource);
    }
    failed
}

/// Like [`evict_path`] for code without a window: the decoded copy and its
/// texture in every window that is not being updated right now (call it
/// from `cx.defer` inside a window update to reach that window too). Never
/// starts a decode.
pub fn forget_path(path: &Path, cx: &mut App) {
    gpui::ImageSource::Resource(resource(path)).evict(cx);
}
