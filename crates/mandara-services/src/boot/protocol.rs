//! The Boot look companion's protocol (`mandara-boot-look serve`). The
//! shell writes one [`Envelope`] as JSON on the companion's input and
//! closes it; the companion answers with one JSON [`Event`] per line, an
//! [`Event::Image`] followed by its raw RGBA8 pixels (`width × height × 4`
//! bytes) at exactly the size asked for.
//!
//! Its root side is a separate command (`mandara-boot-look admin apply
//! <request> | restore <id>`), started by the companion itself through
//! pkexec from its root-owned copy, never by the shell.

use std::path::PathBuf;

use serde::{Deserialize, Serialize};

use super::detect::Detection;
use super::helper::{Outcome, Record};
use super::image::Options;
use super::plan::{Approved, Plan, Request as PlanRequest, Staged};
use super::stage::{FromImage, Imported};
use super::theme::Kind;

/// The companion's subcommand for one request from the shell.
pub const SUBCOMMAND: &str = "serve";
/// Its root side's subcommand (run through pkexec by the companion).
pub const ADMIN: &str = "admin";
/// Most bytes of a request.
pub const MAX_REQUEST_BYTES: usize = 256 << 10;
/// Most bytes of the events of one request, pixels aside (a detection, a
/// plan or an outcome is a few KiB).
pub const MAX_EVENT_BYTES: usize = 4 << 20;
/// Largest picture asked for, per side: pictures are drawn on screen.
pub const MAX_PICTURE_SIDE: u32 = 4096;

/// One request.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(tag = "op", rename_all = "kebab-case")]
pub enum Request {
    /// What this machine boots with, and the backups Boot look kept.
    Status,
    /// Download a catalog theme (`theme` id, `variant` id), check its
    /// pinned SHA-256 and stage it. Reports progress.
    StageCatalog { theme: String, variant: String },
    /// Stage a theme from an archive, a folder or an https link.
    Import { source: String, confirmed_unverified: bool },
    /// Make the splash, the GRUB theme and the Limine wallpaper from an image.
    FromImage { path: PathBuf, options: Options, screen: (u32, u32), menu: (u32, u32) },
    /// Detect the machine and build the plan for `request`.
    Plan { request: PlanRequest },
    /// Apply what you approved: as root, through pkexec (one approval).
    Apply { approved: Approved },
    /// Undo an apply (a backup id), as root through pkexec.
    Restore { id: String },
    /// "Use my image" drawn as the splash at `width × height`.
    ImagePreview { path: PathBuf, options: Options, width: u32, height: u32 },
    /// A theme's own picture drawn to fill `width × height`.
    ThemePreview { kind: Kind, dir: PathBuf, width: u32, height: u32 },
}

/// What the shell writes: the protocol version and the request.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Envelope {
    pub protocol: u32,
    #[serde(flatten)]
    pub request: Request,
}

/// One line of the answer.
#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(tag = "event", rename_all = "kebab-case")]
pub enum Event {
    /// Share done, 0–1.
    Progress { done: f32 },
    Status { detection: Detection, records: Vec<Record> },
    Staged { staged: Staged },
    Imported { imported: Imported },
    Made { made: FromImage },
    Planned { detection: Detection, plan: Plan },
    Outcome { outcome: Outcome },
    /// Raw RGBA8 pixels follow: exactly `width × height × 4` bytes.
    Image { width: u32, height: u32 },
    /// The theme has no picture to show.
    NoPicture,
    Error { message: String },
}

impl Event {
    /// Bytes of the payload that follows this event.
    pub fn payload(&self) -> Option<usize> {
        match self {
            Event::Image { width, height } => Some(rgba_bytes(*width, *height)),
            _ => None,
        }
    }
}

/// Bytes of an RGBA8 picture.
pub fn rgba_bytes(width: u32, height: u32) -> usize {
    width as usize * height as usize * 4
}

/// Whether a picture of this size may be asked for.
pub fn picture_size_ok(width: u32, height: u32) -> bool {
    (1..=MAX_PICTURE_SIDE).contains(&width) && (1..=MAX_PICTURE_SIDE).contains(&height)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::boot::plan::SplashChoice;

    #[test]
    fn requests_round_trip_as_json() {
        let staged = Staged { name: "mandara-vimix-2k".into(), dir: "/home/u/.cache/mandara/boot/stage/grub/mandara-vimix-2k".into(), include: None };
        for request in [
            Request::Status,
            Request::StageCatalog { theme: "vimix".into(), variant: "2k".into() },
            Request::Import { source: "https://example.org/t.tar.gz".into(), confirmed_unverified: true },
            Request::FromImage { path: "/home/u/logo.svg".into(), options: Options::default(), screen: (1920, 1080), menu: (1280, 800) },
            Request::Plan { request: PlanRequest::MenuTheme { theme: staged.clone(), gfxmode: Some("2560x1440".into()) } },
            Request::Apply { approved: Approved { digest: "ab".into(), request: PlanRequest::Splash { theme: SplashChoice::Staged(staged) } } },
            Request::Restore { id: "20261216-101010".into() },
            Request::ImagePreview { path: "/a.png".into(), options: Options::default(), width: 960, height: 540 },
            Request::ThemePreview { kind: Kind::Plymouth, dir: "/t".into(), width: 640, height: 360 },
        ] {
            let envelope = Envelope { protocol: 1, request };
            let json = serde_json::to_string(&envelope).unwrap();
            assert!(json.len() < MAX_REQUEST_BYTES);
            assert_eq!(serde_json::from_str::<Envelope>(&json).unwrap(), envelope, "{json}");
        }
    }

    #[test]
    fn a_detection_survives_the_trip() {
        let det = Detection::unsupported();
        let json = serde_json::to_string(&Event::Status { detection: det.clone(), records: Vec::new() }).unwrap();
        let Event::Status { detection, records } = serde_json::from_str(&json).unwrap() else { panic!("{json}") };
        assert_eq!((detection, records.len()), (det, 0));
        assert_eq!(Event::Image { width: 2, height: 3 }.payload(), Some(24));
        assert!(picture_size_ok(960, 540) && !picture_size_ok(0, 1) && !picture_size_ok(5000, 10));
    }
}
