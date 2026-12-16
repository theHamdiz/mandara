//! `mandara-wallgen serve`: one request from the shell
//! ([`mandara_wallgen_model::protocol`]). The request is read from standard
//! input (bounded), the answer written to standard output as JSON lines,
//! pixels raw after their [`Event::Image`]. Cancellation is the shell
//! killing this process; files being written carry its pid in their
//! temporary names, so the shell sweeps them.

use std::io::{Read, Write};

use mandara_wallgen_model::protocol::{Envelope, Event, MAX_REQUEST_BYTES, Request, preview_size_ok};
use mandara_version::companions::WALLGEN;

/// Serves one request from `input` to `output`. An error the request
/// itself caused is answered as an [`Event::Error`] and returned.
pub fn serve(input: impl Read, mut output: impl Write) -> Result<(), String> {
    let result = read(input).and_then(|envelope| {
        // Messages in the caller's language (its pack is found like the
        // shell's: the companion is always the same version).
        let _lang = mandara_i18n::scoped(envelope.lang.as_deref().and_then(mandara_i18n::Lang::from_code));
        answer(envelope.request, &mut output)
    });
    if let Err(message) = &result {
        line(&mut output, &Event::Error { message: message.clone() }).map_err(|e| e.to_string())?;
    }
    output.flush().map_err(|e| e.to_string())?;
    result
}

fn read(input: impl Read) -> Result<Envelope, String> {
    let mut bytes = Vec::new();
    input.take(MAX_REQUEST_BYTES as u64 + 1).read_to_end(&mut bytes).map_err(|e| e.to_string())?;
    if bytes.len() > MAX_REQUEST_BYTES {
        return Err("request too large".into());
    }
    let envelope: Envelope = serde_json::from_slice(&bytes).map_err(|e| format!("bad request: {e}"))?;
    if envelope.protocol != WALLGEN.protocol {
        return Err(format!("protocol {} is not {}", envelope.protocol, WALLGEN.protocol));
    }
    Ok(envelope)
}

fn line(output: &mut impl Write, event: &Event) -> std::io::Result<()> {
    serde_json::to_writer(&mut *output, event)?;
    output.write_all(b"\n")
}

fn answer(request: Request, output: &mut impl Write) -> Result<(), String> {
    let io = |e: std::io::Error| e.to_string();
    match request {
        Request::Preview { recipe, width, height } => {
            if !preview_size_ok(width, height) {
                return Err(format!("preview size {width}×{height} is out of range"));
            }
            let img = crate::preview(&recipe, width, height);
            line(output, &Event::Image { width, height }).map_err(io)?;
            output.write_all(img.as_raw()).map_err(io)?;
        }
        Request::Sizes { recipe, width, height, formats } => {
            if !preview_size_ok(width, height) {
                return Err(format!("preview size {width}×{height} is out of range"));
            }
            let img = crate::preview(&recipe, width, height);
            for format in formats {
                let bytes = crate::encode(&img, format)?.len() as u64;
                line(output, &Event::Size { format, bytes }).map_err(io)?;
                output.flush().map_err(io)?;
            }
        }
        Request::Save { recipe, options } => {
            line(output, &Event::Progress { done: 0.0 }).map_err(io)?;
            output.flush().map_err(io)?;
            let shared = std::cell::RefCell::new(&mut *output);
            let file = crate::save_announced(&recipe, &options, &|path, recipe_path| committing(&mut **shared.borrow_mut(), path, recipe_path))?;
            line(output, &Event::Progress { done: 1.0 }).map_err(io)?;
            line(output, &Event::Done { file }).map_err(io)?;
        }
        Request::Video { recipe, options, dir } => {
            // Never cancelled from here: the shell stops this process.
            let never = std::sync::atomic::AtomicBool::new(false);
            let shared = std::cell::RefCell::new(&mut *output);
            let failed = std::cell::Cell::new(None);
            let report = |done: f32| {
                let mut out = shared.borrow_mut();
                if let Err(e) = line(&mut *out, &Event::Progress { done }).and_then(|()| out.flush()) {
                    failed.set(Some(e.to_string()));
                }
            };
            let file = crate::render_video_announced(&recipe, &options, &dir, &report, &never, &|path, recipe_path| committing(&mut **shared.borrow_mut(), path, recipe_path))?;
            if let Some(e) = failed.take() {
                return Err(e);
            }
            line(output, &Event::Done { file }).map_err(io)?;
        }
    }
    Ok(())
}

/// Says where the file and its sidecar go, before they are put there.
fn committing(output: &mut impl Write, path: &std::path::Path, recipe_path: &std::path::Path) -> Result<(), String> {
    line(output, &Event::Committing { path: path.to_path_buf(), recipe_path: recipe_path.to_path_buf() }).and_then(|()| output.flush()).map_err(|e| e.to_string())
}

#[cfg(test)]
mod tests {
    use super::*;
    use mandara_wallgen_model::protocol::Event;
    use mandara_wallgen_model::{Format, OutputOptions, Recipe, Resolution, Style, VideoOptions};

    fn ask(request: Request) -> (Result<(), String>, Vec<Event>, Vec<u8>) {
        let input = serde_json::to_vec(&Envelope { protocol: WALLGEN.protocol, lang: None, request }).unwrap();
        let mut out = Vec::new();
        let result = serve(input.as_slice(), &mut out);
        // Lines, with the raw payload after an image event.
        let (mut events, mut payload, mut rest) = (Vec::new(), Vec::new(), out.as_slice());
        while let Some(end) = rest.iter().position(|&b| b == b'\n') {
            let event: Event = serde_json::from_slice(&rest[..end]).unwrap();
            rest = &rest[end + 1..];
            if let Some(n) = event.payload() {
                payload.extend_from_slice(&rest[..n]);
                rest = &rest[n..];
            }
            events.push(event);
        }
        assert!(rest.is_empty(), "nothing after the last line");
        (result, events, payload)
    }

    #[test]
    fn a_preview_is_the_engines_pixels_at_the_size_asked() {
        let recipe = Recipe::random(Some(Style::Mesh), 3);
        let (result, events, pixels) = ask(Request::Preview { recipe: recipe.clone(), width: 48, height: 27 });
        result.unwrap();
        assert_eq!(events, [Event::Image { width: 48, height: 27 }]);
        assert_eq!(pixels, crate::preview(&recipe, 48, 27).into_raw());
        let (result, events, _) = ask(Request::Preview { recipe, width: 0, height: 27 });
        assert!(result.is_err() && matches!(events.as_slice(), [Event::Error { .. }]));
    }

    #[test]
    fn sizes_match_the_encoders() {
        let recipe = Recipe::random(Some(Style::Aurora), 5);
        let formats = vec![Format::WebpLossless, Format::Png, Format::Jpeg { quality: 90 }];
        let (result, events, _) = ask(Request::Sizes { recipe: recipe.clone(), width: 64, height: 36, formats: formats.clone() });
        result.unwrap();
        let img = crate::preview(&recipe, 64, 36);
        let want: Vec<Event> = formats.into_iter().map(|format| Event::Size { format, bytes: crate::encode(&img, format).unwrap().len() as u64 }).collect();
        assert_eq!(events, want);
    }

    #[test]
    fn stills_and_loops_are_written_with_progress() {
        let dir = tempfile::tempdir().unwrap();
        let recipe = Recipe::random(Some(Style::Corniche), 9);
        let options = OutputOptions { resolution: Resolution::Custom { width: 40, height: 22 }, format: Format::Png, dir: dir.path().into(), name: Some("still".into()) };
        let (result, events, _) = ask(Request::Save { recipe: recipe.clone(), options });
        result.unwrap();
        let Some(Event::Done { file }) = events.last() else { panic!("{events:?}") };
        // Where it goes is said before it is put there.
        assert_eq!(events[..3], [Event::Progress { done: 0.0 }, Event::Committing { path: file.path.clone(), recipe_path: file.recipe_path.clone() }, Event::Progress { done: 1.0 }]);
        assert!(file.path.ends_with("still.png") && file.recipe_path.exists());
        assert_eq!(crate::recipe_for(&file.path), Some(recipe.clone()));
        let options = VideoOptions { seconds: 1.0, fps: 3, resolution: Resolution::Custom { width: 32, height: 18 }, ..VideoOptions::default() };
        let (result, events, _) = ask(Request::Video { recipe, options, dir: dir.path().into() });
        result.unwrap();
        let progress: Vec<f32> = events.iter().filter_map(|e| if let Event::Progress { done } = e { Some(*done) } else { None }).collect();
        assert_eq!(progress.len(), 3);
        assert_eq!(progress.last(), Some(&1.0));
        let Some(Event::Done { file }) = events.last() else { panic!("{events:?}") };
        assert_eq!(file.path.extension().unwrap(), "webm");
        assert_eq!(events[events.len() - 2], Event::Committing { path: file.path.clone(), recipe_path: file.recipe_path.clone() });
    }

    /// The companion answers in the caller's language.
    #[test]
    fn errors_come_in_the_callers_language() {
        let dir = tempfile::tempdir().unwrap();
        std::fs::write(dir.path().join("blocker"), b"a file, not a folder").unwrap();
        let out_dir = dir.path().join("blocker/Art");
        let options = OutputOptions { resolution: Resolution::Custom { width: 8, height: 8 }, format: Format::Png, dir: out_dir.clone(), name: Some("x".into()) };
        let cause = std::fs::create_dir_all(&out_dir).unwrap_err().to_string();
        let path = out_dir.join("x.png").display().to_string();
        for lang in [mandara_i18n::Lang::En, mandara_i18n::Lang::Fr] {
            let request = Request::Save { recipe: Recipe::random(None, 1), options: options.clone() };
            let input = serde_json::to_vec(&Envelope { protocol: WALLGEN.protocol, lang: Some(lang.code().into()), request }).unwrap();
            let mut out = Vec::new();
            let expected = mandara_i18n::with_language(Some(lang), || mandara_i18n::tf("Could not write {path}: {error}", &[("path", &path), ("error", &cause)]));
            assert_eq!(serve(input.as_slice(), &mut out).unwrap_err(), expected);
        }
    }

    #[test]
    fn bad_requests_are_answered_with_an_error() {
        let mut out = Vec::new();
        assert!(serve(&b"{\"protocol\":99,\"op\":\"preview\"}"[..], &mut out).is_err());
        assert!(String::from_utf8_lossy(&out).starts_with("{\"event\":\"error\""));
        let mut out = Vec::new();
        let huge = vec![b' '; MAX_REQUEST_BYTES + 1];
        assert_eq!(serve(huge.as_slice(), &mut out).unwrap_err(), "request too large");
        let recipe = Recipe::random(None, 1);
        let request = serde_json::to_string(&Envelope { protocol: WALLGEN.protocol + 1, lang: None, request: Request::Preview { recipe, width: 4, height: 4 } }).unwrap();
        let mut out = Vec::new();
        assert!(serve(request.as_bytes(), &mut out).unwrap_err().contains("protocol"));
    }
}
