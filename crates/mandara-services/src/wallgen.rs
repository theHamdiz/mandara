//! The wallpaper generator's engine, run as its companion
//! (`mandara-wallgen serve`, [`mandara_wallgen_model::protocol`]): previews
//! at the size they are drawn, size estimates, stills and video loops. The
//! shell and Studio link only the recipes and files
//! ([`mandara_wallgen_model`]); every render happens in the companion and
//! its memory ends with it. Blocking: call on a background thread.

use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::Duration;

use image::RgbImage;
use mandara_i18n::{t, tf};
use mandara_version::companions::WALLGEN;
use mandara_wallgen_model::protocol::{Envelope, Event, MAX_EVENT_BYTES, MAX_REQUEST_BYTES, Request, SUBCOMMAND, preview_size_ok, rgb_bytes};
use mandara_wallgen_model::output::{Sidecar, io_error, write_atomic};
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

/// The request as the companion reads it, in this thread's language;
/// refused here when it is larger than the companion accepts (the
/// companion would refuse it anyway).
fn envelope(request: Request) -> Result<Vec<u8>, String> {
    let body = serde_json::to_vec(&Envelope::new(request)).map_err(|e| e.to_string())?;
    if body.len() > MAX_REQUEST_BYTES {
        return Err(tf("This request is too large for {binary}", &[("binary", &WALLGEN.binary)]));
    }
    Ok(body)
}

/// Runs `request`, handing every event to `on`; pixels arrive as the
/// image. `dir`: where a run that didn't finish (cancelled, out of time,
/// failed) leaves no partial file.
fn ask(request: Request, deadline: Duration, max_output: usize, cancel: Option<&AtomicBool>, dir: Option<&Path>, mut on: impl FnMut(Event, Option<Vec<u8>>) -> Result<(), String>) -> Result<(), String> {
    let program = companion_run::locate(&WALLGEN)?;
    let body = envelope(request)?;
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
        Ok(Finish::OutOfTime) => Err(companion_run::late_message(&WALLGEN)),
        Err(e) => Err(e),
    }
}

/// A fast render of `recipe` at `width × height`, the size it is drawn.
/// Only what the renderer reads is sent ([`Recipe::for_rendering`]): keys
/// a newer version stored in the recipe never make a preview too large.
pub fn preview(recipe: &Recipe, width: u32, height: u32) -> Result<RgbImage, String> {
    if !preview_size_ok(width, height) {
        return Err(format!("preview size {width}×{height} is out of range"));
    }
    let mut image = None;
    ask(Request::Preview { recipe: recipe.for_rendering(), width, height }, PREVIEW_DEADLINE, rgb_bytes(width, height) + MAX_EVENT_BYTES, None, None, |event, pixels| {
        if let (Event::Image { width: w, height: h }, Some(pixels)) = (event, pixels)
            && (w, h) == (width, height)
        {
            image = RgbImage::from_raw(w, h, pixels);
        }
        Ok(())
    })?;
    image.ok_or_else(|| format!("{}: no picture", WALLGEN.binary))
}

/// The encoded size of the `width × height` preview in each of `formats`
/// (sent like [`preview`]'s recipe).
pub fn sizes(recipe: &Recipe, width: u32, height: u32, formats: &[Format]) -> Result<Vec<(Format, u64)>, String> {
    let mut sizes = Vec::with_capacity(formats.len());
    ask(Request::Sizes { recipe: recipe.for_rendering(), width, height, formats: formats.to_vec() }, PREVIEW_DEADLINE, MAX_EVENT_BYTES, None, None, |event, _| {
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
/// cancel (or the deadline, or a failure) landed goes too. The companion
/// names the file as soon as it and its sidecar are in place, under a name
/// no other file had ([`Event::Committed`]), and a stopped run still hands
/// over what it said by then, so a file committed just before the stop is
/// known and removed; only this run's own files ever are. A run stopped
/// between putting them in place and saying so leaves a whole wallpaper
/// with its recipe (pruned like any other), never half of one.
fn written(request: Request, deadline: Duration, dir: &Path, progress: &dyn Fn(f32), cancel: &AtomicBool) -> Result<Generated, String> {
    // What a companion that died with an earlier caller left here.
    companion_run::sweep_orphaned(dir, ours);
    let mut file = None;
    let mut committing = None;
    let result = ask(request, deadline, MAX_EVENT_BYTES, Some(cancel), Some(dir), |event, _| {
        match event {
            Event::Progress { done } => progress(done),
            Event::Committed { path, recipe_path } => committing = Some((path, recipe_path)),
            Event::Done { file: f } => file = Some(f),
            _ => {}
        }
        Ok(())
    });
    kept(result, file, committing, cancel.load(Ordering::Acquire))
}

/// The file a writing run keeps: its file when it finished and wasn't
/// cancelled; otherwise the file it named (always one it made under a
/// fresh name) is removed with its sidecar.
fn kept(result: Result<(), String>, file: Option<Generated>, committing: Option<(PathBuf, PathBuf)>, cancelled: bool) -> Result<Generated, String> {
    match (result, file) {
        (Ok(()), Some(file)) if !cancelled => Ok(file),
        (result, file) => {
            if let Some((path, recipe_path)) = file.as_ref().map(|f| (f.path.clone(), f.recipe_path.clone())).or(committing) {
                let _ = std::fs::remove_file(&path);
                let _ = std::fs::remove_file(&recipe_path);
            }
            Err(match result {
                Err(e) => e,
                Ok(()) if cancelled => t("Cancelled").into(),
                Ok(()) => format!("{}: no file", WALLGEN.binary),
            })
        }
    }
}

/// A written file's sidecar, made by the companion from what the renderer
/// reads, completed with the whole `recipe` (keys a newer version stored
/// stay with the file). A sidecar that can't be completed takes the file
/// with it: the run then failed and leaves nothing.
fn completed(file: Result<Generated, String>, recipe: &Recipe) -> Result<Generated, String> {
    let file = file?;
    if recipe.for_rendering() == *recipe {
        return Ok(file);
    }
    let done = (|| {
        let text = std::fs::read_to_string(&file.recipe_path).map_err(|e| format!("{}: {e}", file.recipe_path.display()))?;
        let mut sidecar: Sidecar = toml::from_str(&text).map_err(|e| format!("{}: {e}", file.recipe_path.display()))?;
        sidecar.recipe = recipe.clone();
        let text = toml::to_string_pretty(&sidecar).map_err(|e| e.to_string())?;
        write_atomic(&file.recipe_path, text.as_bytes()).map_err(|e| io_error(&file.recipe_path, &e))
    })();
    match done {
        Ok(()) => Ok(file),
        Err(e) => {
            let _ = std::fs::remove_file(&file.path);
            let _ = std::fs::remove_file(&file.recipe_path);
            Err(e)
        }
    }
}

/// Renders `recipe` at `options.resolution` and writes it to `options.dir`
/// with its recipe sidecar. Setting `cancel` stops the companion at once;
/// nothing is left behind. Only what the renderer reads is sent (like
/// [`preview`]), so any stored recipe can be saved.
pub fn save(recipe: &Recipe, options: &OutputOptions, progress: &dyn Fn(f32), cancel: &AtomicBool) -> Result<Generated, String> {
    completed(written(Request::Save { recipe: recipe.for_rendering(), options: options.clone() }, SAVE_DEADLINE, &options.dir, progress, cancel), recipe)
}

/// Renders the recipe's seamless loop to `dir` as AV1 WebM with its recipe
/// sidecar. `progress` gets 0–1 as frames are encoded; setting `cancel`
/// stops the companion at once and removes the partial file. Sent like
/// [`save`]'s recipe.
pub fn render_video(recipe: &Recipe, options: &VideoOptions, dir: &Path, progress: &dyn Fn(f32), cancel: &AtomicBool) -> Result<Generated, String> {
    completed(written(Request::Video { recipe: recipe.for_rendering(), options: options.clone(), dir: dir.to_path_buf() }, VIDEO_DEADLINE, dir, progress, cancel), recipe)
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
        let kept_file = kept(Ok(()), Some(file(dir.path())), None, false).unwrap();
        assert!(kept_file.path.exists() && kept_file.recipe_path.exists());
        for (result, cancelled) in [(Ok(()), true), (Err("took too long".to_string()), false), (Err("Cancelled".to_string()), true)] {
            let f = file(dir.path());
            let error = kept(result.clone(), Some(f.clone()), None, cancelled).unwrap_err();
            assert!(!f.path.exists() && !f.recipe_path.exists(), "{result:?} {cancelled}");
            assert!(!error.is_empty());
        }
        assert!(kept(Ok(()), None, None, false).unwrap_err().contains("no file"));
    }

    /// Stopped after the companion committed its file but before its
    /// `Done` was read: the file it named beforehand goes with its sidecar.
    #[test]
    fn a_file_committed_just_before_a_stop_is_removed() {
        let dir = tempfile::tempdir().unwrap();
        for (result, cancelled) in [(Err("Cancelled".to_string()), true), (Err("took too long".to_string()), false), (Ok(()), true)] {
            let f = file(dir.path());
            assert!(kept(result, None, Some((f.path.clone(), f.recipe_path.clone())), cancelled).is_err());
            assert!(!f.path.exists() && !f.recipe_path.exists());
        }
    }

    /// Previews send only what the renderer reads: a stored recipe full of
    /// keys from a newer version still fits the request.
    #[test]
    fn previews_send_only_what_the_renderer_reads() {
        let mut recipe = Recipe::random(Some(mandara_wallgen_model::Style::Aurora), 4);
        for i in 0..1500 {
            recipe.params.insert(format!("from-a-newer-version-{i:0>27}"), 1.0);
        }
        assert!(envelope(Request::Preview { recipe: recipe.clone(), width: 64, height: 36 }).unwrap_err().contains("too large"));
        let body = envelope(Request::Preview { recipe: recipe.for_rendering(), width: 64, height: 36 }).unwrap();
        let sent: Envelope = serde_json::from_slice(&body).unwrap();
        let Request::Preview { recipe: sent, .. } = sent.request else { panic!() };
        assert!(sent.params.keys().all(|k| recipe.style.spec(k).is_some()));
        assert_eq!(sent.for_rendering(), sent, "nothing the renderer reads is dropped");
    }

    /// A stored recipe full of keys from a newer version is saved: the
    /// request carries what the renderer reads, and the sidecar is then
    /// completed with every key. One that can't be completed leaves
    /// nothing.
    #[test]
    fn stored_recipes_of_any_size_are_saved_whole() {
        let dir = tempfile::tempdir().unwrap();
        let mut recipe = Recipe::random(Some(mandara_wallgen_model::Style::Aurora), 4);
        for i in 0..1500 {
            recipe.params.insert(format!("from-a-newer-version-{i:0>27}"), 1.0);
        }
        let options = OutputOptions { resolution: mandara_wallgen_model::Resolution::Custom { width: 8, height: 8 }, format: Format::Png, dir: dir.path().into(), name: None };
        let video = VideoOptions::default();
        assert!(envelope(Request::Save { recipe: recipe.clone(), options: options.clone() }).unwrap_err().contains("too large"));
        assert!(envelope(Request::Save { recipe: recipe.for_rendering(), options: options.clone() }).is_ok());
        assert!(envelope(Request::Video { recipe: recipe.for_rendering(), options: video, dir: dir.path().into() }).is_ok());
        // What the companion wrote, from the recipe it was sent.
        let path = dir.path().join("a.png");
        std::fs::write(&path, b"png").unwrap();
        let recipe_path = mandara_wallgen_model::output::write_sidecar(&path, &recipe.for_rendering(), 8, 8, "image", "test").unwrap();
        let file = Generated { path: path.clone(), recipe_path: recipe_path.clone(), width: 8, height: 8, bytes: 3 };
        let kept = completed(Ok(file.clone()), &recipe).unwrap();
        assert_eq!(mandara_wallgen_model::recipe_for(&kept.path), Some(recipe.clone()), "every stored key is in the sidecar");
        // A sidecar that can't be read back: the file goes with it.
        std::fs::write(&recipe_path, b"not toml").unwrap();
        assert!(completed(Ok(file.clone()), &recipe).is_err());
        assert!(!path.exists() && !recipe_path.exists());
        // A failed run, or a recipe with nothing to add, is passed through.
        assert_eq!(completed(Err("x".into()), &recipe).unwrap_err(), "x");
        let plain = recipe.for_rendering();
        let untouched = Generated { path: dir.path().join("none.png"), ..file };
        assert_eq!(completed(Ok(untouched.clone()), &plain).unwrap(), untouched);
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
