//! The wallpaper generator companion's protocol (`mandara-wallgen serve`).
//! The shell writes one [`Envelope`] as JSON on the companion's input and
//! closes it; the companion answers with one JSON [`Event`] per line, an
//! [`Event::Image`] followed by its raw RGB8 pixels (`width × height × 3`
//! bytes, rows top to bottom) at exactly the size asked for, so the picture
//! is drawn as it arrives with nothing to decode.

use std::path::PathBuf;

use serde::{Deserialize, Serialize};

use crate::output::{Format, Generated, OutputOptions};
use crate::recipe::Recipe;
use crate::video::VideoOptions;

/// The companion's subcommand.
pub const SUBCOMMAND: &str = "serve";
/// Most bytes of a request (a recipe and its options are a few hundred).
pub const MAX_REQUEST_BYTES: usize = 64 << 10;
/// Most bytes of the events of one request, pixels aside (a video loop
/// reports progress once per frame, at most 3600 frames).
pub const MAX_EVENT_BYTES: usize = 1 << 20;
/// Largest preview, in pixels per side: previews are drawn on screen.
pub const MAX_PREVIEW_SIDE: u32 = 4096;

/// One request.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(tag = "op", rename_all = "kebab-case")]
pub enum Request {
    /// A fast render at the size it is drawn (Studio's preview, thumbnails).
    Preview { recipe: Recipe, width: u32, height: u32 },
    /// The same preview encoded in each format, for file-size estimates.
    Sizes { recipe: Recipe, width: u32, height: u32, formats: Vec<Format> },
    /// A still, written with its recipe sidecar. Like every request it
    /// carries what the renderer reads ([`Recipe::for_rendering`]): the
    /// caller completes the sidecar with keys a newer version stored.
    Save { recipe: Recipe, options: OutputOptions },
    /// A seamless loop, written to `dir` with its recipe sidecar (sent
    /// like [`Request::Save`]'s recipe).
    Video {
        recipe: Recipe,
        options: VideoOptions,
        #[serde(with = "mandara_version::wire_path")]
        dir: PathBuf,
    },
}

/// What the shell writes: the protocol version and the request.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Envelope {
    pub protocol: u32,
    /// The caller's language (`fr`, …): the companion's messages come in
    /// it. Absent or unknown: English.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub lang: Option<String>,
    #[serde(flatten)]
    pub request: Request,
}

impl Envelope {
    /// `request` from this thread, in the language it shows.
    pub fn new(request: Request) -> Self {
        Self { protocol: mandara_version::companions::WALLGEN.protocol, lang: Some(mandara_i18n::language().code().into()), request }
    }
}

/// One line of the answer.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(tag = "event", rename_all = "kebab-case")]
pub enum Event {
    /// Raw RGB8 pixels follow: exactly `width × height × 3` bytes.
    Image { width: u32, height: u32 },
    /// The encoded size of the preview in `format`.
    Size { format: Format, bytes: u64 },
    /// Share done, 0–1.
    Progress { done: f32 },
    /// The file and its sidecar are in place, under a name no other file
    /// had ([`crate::output::publish`]), said (and flushed) at once: both
    /// are this request's own, so a caller that stops the companion from
    /// here on knows what to remove, even if it never reads [`Event::Done`].
    Committed {
        #[serde(with = "mandara_version::wire_path")]
        path: PathBuf,
        #[serde(with = "mandara_version::wire_path")]
        recipe_path: PathBuf,
    },
    /// The written file.
    Done { file: Generated },
    Error { message: String },
}

impl Event {
    /// Bytes of the payload that follows this event.
    pub fn payload(&self) -> Option<usize> {
        match self {
            Event::Image { width, height } => Some(rgb_bytes(*width, *height)),
            _ => None,
        }
    }
}

/// Bytes of an RGB8 picture.
pub fn rgb_bytes(width: u32, height: u32) -> usize {
    width as usize * height as usize * 3
}

/// Whether a preview of this size may be asked for.
pub fn preview_size_ok(width: u32, height: u32) -> bool {
    (1..=MAX_PREVIEW_SIDE).contains(&width) && (1..=MAX_PREVIEW_SIDE).contains(&height)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::style::Style;

    #[test]
    fn requests_and_events_round_trip_as_json() {
        let recipe = Recipe::random(Some(Style::Corniche), 7);
        for request in [
            Request::Preview { recipe: recipe.clone(), width: 640, height: 360 },
            Request::Sizes { recipe: recipe.clone(), width: 640, height: 360, formats: Format::ALL.to_vec() },
            Request::Save { recipe: recipe.clone(), options: OutputOptions { resolution: crate::Resolution::Qhd1440, format: Format::Jpeg { quality: 80 }, dir: "/tmp/w".into(), name: Some("x".into()) } },
            Request::Video { recipe: recipe.clone(), options: VideoOptions::default(), dir: "/tmp/w".into() },
        ] {
            let envelope = Envelope { protocol: 1, lang: Some("de".into()), request };
            let json = serde_json::to_string(&envelope).unwrap();
            assert!(json.len() < MAX_REQUEST_BYTES);
            assert_eq!(serde_json::from_str::<Envelope>(&json).unwrap(), envelope, "{json}");
        }
        let image = Event::Image { width: 4, height: 2 };
        assert_eq!(image.payload(), Some(24));
        let json = serde_json::to_string(&image).unwrap();
        assert_eq!(json, r#"{"event":"image","width":4,"height":2}"#);
        assert_eq!(serde_json::from_str::<Event>(&json).unwrap(), image);
        assert_eq!(Event::Progress { done: 0.5 }.payload(), None);
    }

    /// An output folder or a file whose name isn't UTF-8 (a home folder in
    /// a legacy encoding) goes and comes back byte for byte.
    #[test]
    fn paths_that_are_not_utf8_survive_the_trip() {
        use std::os::unix::ffi::OsStringExt as _;
        let odd = |name: &[u8]| PathBuf::from(std::ffi::OsString::from_vec([b"/home/\xe9l\xe8ve/".as_slice(), name].concat()));
        let recipe = Recipe::random(Some(Style::Mesh), 3);
        for request in [
            Request::Save { recipe: recipe.clone(), options: OutputOptions { resolution: crate::Resolution::Fhd1080, format: Format::Png, dir: odd(b"Art"), name: None } },
            Request::Video { recipe, options: VideoOptions::default(), dir: odd(b"Art") },
        ] {
            let envelope = Envelope { protocol: 1, lang: None, request };
            let json = serde_json::to_string(&envelope).unwrap();
            assert_eq!(serde_json::from_str::<Envelope>(&json).unwrap(), envelope, "{json}");
        }
        for event in [Event::Committed { path: odd(b"a.webp"), recipe_path: odd(b".a.webp.recipe.toml") }, Event::Done { file: Generated { path: odd(b"a.webp"), recipe_path: odd(b".a.webp.recipe.toml"), width: 4, height: 2, bytes: 9 } }] {
            let json = serde_json::to_string(&event).unwrap();
            assert_eq!(serde_json::from_str::<Event>(&json).unwrap(), event, "{json}");
        }
    }

    #[test]
    fn previews_are_bounded() {
        assert!(preview_size_ok(640, 360) && preview_size_ok(4096, 4096));
        assert!(!preview_size_ok(0, 10) && !preview_size_ok(10, 4097));
    }
}
