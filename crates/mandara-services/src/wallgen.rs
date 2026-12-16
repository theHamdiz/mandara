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
/// image. `dir`: where a run that didn't finish (cancelled, out of time,
/// failed) leaves no partial file.
fn ask(request: Request, deadline: Duration, max_output: usize, cancel: Option<&AtomicBool>, dir: Option<&Path>, mut on: impl FnMut(Event, Option<Vec<u8>>) -> Result<(), String>) -> Result<(), String> {
    let program = companion_run::locate(&WALLGEN)?;
    let body = serde_json::to_vec(&Envelope { protocol: WALLGEN.protocol, request }).map_err(|e| e.to_string())?;
    let mut pending: Option<Event> = None;
    let mut error: Option<String> = None;
    let sweep = |pid: u32| {
        if let Some(dir) = dir {
            companion_run::sweep_partial(dir, pid);
        }
    };
    let finish = companion_run::run(Run { companion: &WALLGEN, program: &program, args: &[SUBCOMMAND], request: &body, deadline, max_output, cancel, leftovers: Some(&sweep) }, |message| match message {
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
        Ok(Finish::Cancelled) => Err(t("Cancelled").into()),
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

/// Whether `name` (inside `.<name>.tmp-<pid>`) is a file this generator
/// writes: a picture, a loop or a recipe sidecar.
fn ours(name: &str) -> bool {
    [".webp", ".png", ".jpg", ".webm", ".toml"].iter().any(|ext| name.ends_with(ext))
}

/// Follows a writing request to its file. Only a run that finished, and
/// wasn't cancelled meanwhile, keeps its file: a file finished as the
/// cancel (or the deadline, or a failure) landed goes too, so nothing is
/// left behind.
fn written(request: Request, deadline: Duration, dir: &Path, progress: &dyn Fn(f32), cancel: &AtomicBool) -> Result<Generated, String> {
    // What a companion that died with an earlier caller left here.
    companion_run::sweep_orphaned(dir, ours);
    let mut file = None;
    let result = ask(request, deadline, MAX_EVENT_BYTES, Some(cancel), Some(dir), |event, _| {
        match event {
            Event::Progress { done } => progress(done),
            Event::Done { file: f } => file = Some(f),
            _ => {}
        }
        Ok(())
    });
    kept(result, file, cancel.load(Ordering::Acquire))
}

/// The file a writing run keeps: its file when it finished and wasn't
/// cancelled; otherwise the file it announced (always a fresh name) is
/// removed with its sidecar.
fn kept(result: Result<(), String>, file: Option<Generated>, cancelled: bool) -> Result<Generated, String> {
    match (result, file) {
        (Ok(()), Some(file)) if !cancelled => Ok(file),
        (result, file) => {
            if let Some(f) = &file {
                let _ = std::fs::remove_file(&f.path);
                let _ = std::fs::remove_file(&f.recipe_path);
            }
            Err(match result {
                Err(e) => e,
                Ok(()) if cancelled => t("Cancelled").into(),
                Ok(()) => format!("{}: no file", WALLGEN.binary),
            })
        }
    }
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

#[cfg(test)]
mod tests {
    use super::*;

    fn file(dir: &Path) -> Generated {
        let path = dir.join("loop.webm");
        let recipe_path = dir.join(".loop.webm.recipe.toml");
        std::fs::write(&path, b"video").unwrap();
        std::fs::write(&recipe_path, b"recipe").unwrap();
        Generated { path, recipe_path, width: 8, height: 8, bytes: 5 }
    }

    /// A file finished as the cancel landed, or by a run that then failed
    /// or ran out of time, goes with its sidecar; a finished one stays.
    #[test]
    fn only_a_finished_uncancelled_run_keeps_its_file() {
        let dir = tempfile::tempdir().unwrap();
        let kept_file = kept(Ok(()), Some(file(dir.path())), false).unwrap();
        assert!(kept_file.path.exists() && kept_file.recipe_path.exists());
        for (result, cancelled) in [(Ok(()), true), (Err("took too long".to_string()), false), (Err("Cancelled".to_string()), true)] {
            let f = file(dir.path());
            let error = kept(result.clone(), Some(f.clone()), cancelled).unwrap_err();
            assert!(!f.path.exists() && !f.recipe_path.exists(), "{result:?} {cancelled}");
            assert!(!error.is_empty());
        }
        assert!(kept(Ok(()), None, false).unwrap_err().contains("no file"));
    }

    #[test]
    fn only_the_generators_own_temporary_files_are_recognised() {
        for name in ["a.webp", "a.png", "a.jpg", "loop.webm", ".a.webp.recipe.toml"] {
            assert!(ours(name), "{name}");
        }
        for name in ["notes.txt", "a.webp.bak", "draft"] {
            assert!(!ours(name), "{name}");
        }
    }
}
