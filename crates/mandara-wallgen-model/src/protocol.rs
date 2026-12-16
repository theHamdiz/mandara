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
    /// A still, written with its recipe sidecar.
    Save { recipe: Recipe, options: OutputOptions },
    /// A seamless loop, written to `dir` with its recipe sidecar.
    Video { recipe: Recipe, options: VideoOptions, dir: PathBuf },
}

/// What the shell writes: the protocol version and the request.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Envelope {
    pub protocol: u32,
    #[serde(flatten)]
    pub request: Request,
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
            let envelope = Envelope { protocol: 1, request };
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

    #[test]
    fn previews_are_bounded() {
        assert!(preview_size_ok(640, 360) && preview_size_ok(4096, 4096));
        assert!(!preview_size_ok(0, 10) && !preview_size_ok(10, 4097));
    }
}
