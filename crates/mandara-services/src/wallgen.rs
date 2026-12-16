//! The wallpaper generator's engine, run as its companion
//! (`mandara-wallgen serve`, [`mandara_wallgen_model::protocol`]): previews
//! at the size they are drawn, size estimates, stills and video loops. The
//! shell and Studio link only the recipes and files
//! ([`mandara_wallgen_model`]); every render happens in the companion and
//! its memory ends with it. Blocking: call on a background thread.

use std::path::Path;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::Duration;

use image::RgbImage;
use mandara_i18n::t;
use mandara_version::companions::WALLGEN;
use mandara_wallgen_model::protocol::{Envelope, Event, MAX_EVENT_BYTES, Request, SUBCOMMAND, preview_size_ok, rgb_bytes};
use mandara_wallgen_model::{Format, Generated, OutputOptions, Recipe, VideoOptions};

use crate::companion_run::{self, Finish, Message, Run};

/// Longest a preview or a size estimate may take.
const PREVIEW_DEADLINE: Duration = Duration::from_secs(60);
/// Longest a still may take (an 8K render of the finest style is minutes).
const SAVE_DEADLINE: Duration = Duration::from_secs(30 * 60);
/// Longest a video loop may take (a minute at 60 fps in 8K is hours).
const VIDEO_DEADLINE: Duration = Duration::from_secs(12 * 60 * 60);

/// Whether the companion is installed.
pub fn available() -> bool {
    companion_run::locate(&WALLGEN).is_ok()
}

/// The message shown when it isn't.
pub fn missing_message() -> String {
    companion_run::missing_message(&WALLGEN)
}

/// Runs `request`, handing every event to `on`; pixels arrive as the
/// image. `dir`: where a cancelled run's partial files are swept.
fn ask(request: Request, deadline: Duration, max_output: usize, cancel: Option<&AtomicBool>, dir: Option<&Path>, mut on: impl FnMut(Event, Option<Vec<u8>>) -> Result<(), String>) -> Result<(), String> {
    let program = companion_run::locate(&WALLGEN)?;
    let body = serde_json::to_vec(&Envelope { protocol: WALLGEN.protocol, request }).map_err(|e| e.to_string())?;
    let mut pending: Option<Event> = None;
    let mut error: Option<String> = None;
    let finish = companion_run::run(Run { companion: &WALLGEN, program: &program, args: &[SUBCOMMAND], request: &body, deadline, max_output, cancel }, |message| match message {
        Message::Line(line) => {
            let event: Event = serde_json::from_slice(line).map_err(|e| format!("{}: {e}", WALLGEN.binary))?;
            if let Event::Error { message } = &event {
                error = Some(message.clone());
                return Ok(None);
            }
            match event.payload() {
                Some(size) => {
                    pending = Some(event);
                    Ok(Some(size))
                }
                None => on(event, None).map(|()| None),
            }
        }
        Message::Payload(bytes) => match pending.take() {
            Some(event) => on(event, Some(bytes)).map(|()| None),
            None => Err(format!("{}: unexpected data", WALLGEN.binary)),
        },
    });
    match finish {
        _ if error.is_some() => Err(error.unwrap_or_default()),
        Ok(Finish::Done) => Ok(()),
        Ok(Finish::Cancelled { pid }) => {
            if let Some(dir) = dir {
                companion_run::sweep_partial(dir, pid);
            }
            Err(t("Cancelled").into())
        }
        Err(e) => Err(e),
    }
}

/// A fast render of `recipe` at `width × height`, the size it is drawn.
pub fn preview(recipe: &Recipe, width: u32, height: u32) -> Result<RgbImage, String> {
    if !preview_size_ok(width, height) {
        return Err(format!("preview size {width}×{height} is out of range"));
    }
    let mut image = None;
    ask(Request::Preview { recipe: recipe.clone(), width, height }, PREVIEW_DEADLINE, rgb_bytes(width, height) + MAX_EVENT_BYTES, None, None, |event, pixels| {
        if let (Event::Image { width: w, height: h }, Some(pixels)) = (event, pixels)
            && (w, h) == (width, height)
        {
            image = RgbImage::from_raw(w, h, pixels);
        }
        Ok(())
    })?;
    image.ok_or_else(|| format!("{}: no picture", WALLGEN.binary))
}

/// The encoded size of the `width × height` preview in each of `formats`.
pub fn sizes(recipe: &Recipe, width: u32, height: u32, formats: &[Format]) -> Result<Vec<(Format, u64)>, String> {
    let mut sizes = Vec::with_capacity(formats.len());
    ask(Request::Sizes { recipe: recipe.clone(), width, height, formats: formats.to_vec() }, PREVIEW_DEADLINE, MAX_EVENT_BYTES, None, None, |event, _| {
        if let Event::Size { format, bytes } = event {
            sizes.push((format, bytes));
        }
        Ok(())
    })?;
    Ok(sizes)
}

/// Follows a writing request to its file.
fn written(request: Request, deadline: Duration, dir: &Path, progress: &dyn Fn(f32), cancel: &AtomicBool) -> Result<Generated, String> {
    let mut file = None;
    ask(request, deadline, MAX_EVENT_BYTES, Some(cancel), Some(dir), |event, _| {
        match event {
            Event::Progress { done } => progress(done),
            Event::Done { file: f } => file = Some(f),
            _ => {}
        }
        Ok(())
    })?;
    if cancel.load(Ordering::Acquire) {
        // Finished as the cancel landed: the file goes, as it would have.
        if let Some(f) = &file {
            let _ = std::fs::remove_file(&f.path);
            let _ = std::fs::remove_file(&f.recipe_path);
        }
        return Err(t("Cancelled").into());
    }
    file.ok_or_else(|| format!("{}: no file", WALLGEN.binary))
}

/// Renders `recipe` at `options.resolution` and writes it to `options.dir`
/// with its recipe sidecar. Setting `cancel` stops the companion at once;
/// nothing is left behind.
pub fn save(recipe: &Recipe, options: &OutputOptions, progress: &dyn Fn(f32), cancel: &AtomicBool) -> Result<Generated, String> {
    written(Request::Save { recipe: recipe.clone(), options: options.clone() }, SAVE_DEADLINE, &options.dir, progress, cancel)
}

/// Renders the recipe's seamless loop to `dir` as AV1 WebM with its recipe
/// sidecar. `progress` gets 0–1 as frames are encoded; setting `cancel`
/// stops the companion at once and removes the partial file.
pub fn render_video(recipe: &Recipe, options: &VideoOptions, dir: &Path, progress: &dyn Fn(f32), cancel: &AtomicBool) -> Result<Generated, String> {
    written(Request::Video { recipe: recipe.clone(), options: options.clone(), dir: dir.to_path_buf() }, VIDEO_DEADLINE, dir, progress, cancel)
}
