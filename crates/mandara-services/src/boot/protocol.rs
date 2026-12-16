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
    /// What this machine boots with, and the newest apply Restore can
    /// still undo. The whole history isn't sent: however long it grows,
    /// the answer stays small (the shell lists it from the backup folder
    /// itself).
    Status,
    /// Download a catalog theme (`theme` id, `variant` id), check its
    /// pinned SHA-256 and stage it. Reports progress.
    StageCatalog { theme: String, variant: String },
    /// Stage a theme from an archive, a folder or an https link.
    Import { source: String, confirmed_unverified: bool },
    /// Make the splash, the GRUB theme and the Limine wallpaper from an image.
    FromImage {
        #[serde(with = "mandara_version::wire_path")]
        path: PathBuf,
        options: Options,
        screen: (u32, u32),
        menu: (u32, u32),
    },
    /// Detect the machine and build the plan for `request`.
    Plan { request: PlanRequest },
    /// Apply what you approved: as root, through pkexec (one approval).
    /// `operation`: the id the root side notes it under
    /// ([`super::helper::operation`]).
    Apply {
        approved: Approved,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        operation: Option<String>,
    },
    /// Undo an apply (a backup id), as root through pkexec.
    Restore {
        id: String,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        operation: Option<String>,
    },
    /// "Use my image" drawn as the splash at `width × height`.
    ImagePreview {
        #[serde(with = "mandara_version::wire_path")]
        path: PathBuf,
        options: Options,
        width: u32,
        height: u32,
    },
    /// A theme's own picture drawn to fill `width × height`.
    ThemePreview {
        kind: Kind,
        #[serde(with = "mandara_version::wire_path")]
        dir: PathBuf,
        width: u32,
        height: u32,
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
        Self { protocol: mandara_version::companions::BOOT_LOOK.protocol, lang: Some(mandara_i18n::language().code().into()), request }
    }
}

/// One line of the answer.
#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(tag = "event", rename_all = "kebab-case")]
pub enum Event {
    /// Share done, 0–1.
    Progress { done: f32 },
    Status { detection: Detection, latest: Option<Record> },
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
            Request::Apply { approved: Approved { digest: "ab".into(), request: PlanRequest::Splash { theme: SplashChoice::Staged(staged) } }, operation: Some("19a2b3c4-7f".into()) },
            Request::Restore { id: "20261216-101010".into(), operation: None },
            Request::ImagePreview { path: "/a.png".into(), options: Options::default(), width: 960, height: 540 },
            Request::ThemePreview { kind: Kind::Plymouth, dir: "/t".into(), width: 640, height: 360 },
        ] {
            let envelope = Envelope { protocol: 1, lang: Some("fr".into()), request };
            let json = serde_json::to_string(&envelope).unwrap();
            assert!(json.len() < MAX_REQUEST_BYTES);
            assert_eq!(serde_json::from_str::<Envelope>(&json).unwrap(), envelope, "{json}");
        }
    }

    /// A picture named in another encoding reaches the companion as it is:
    /// every path a request or an answer carries keeps its bytes.
    #[test]
    fn paths_that_are_not_utf8_survive_the_trip() {
        use std::os::unix::ffi::OsStringExt as _;
        let odd = |name: &[u8]| PathBuf::from(std::ffi::OsString::from_vec([b"/home/u/".as_slice(), name].concat()));
        let staged = Staged { name: "mandara-splash".into(), dir: odd(b"cache\xff/mandara-splash"), include: None };
        for request in [
            Request::ImagePreview { path: odd(b"logo\xff.png"), options: Options::default(), width: 960, height: 540 },
            Request::FromImage { path: odd(b"\xe9t\xe9.svg"), options: Options::default(), screen: (1920, 1080), menu: (1280, 800) },
            Request::ThemePreview { kind: Kind::Grub, dir: odd(b"t\xff"), width: 64, height: 36 },
            Request::Plan { request: PlanRequest::LimineStyle { style: crate::boot::plan::LimineStyle { wallpaper: Some(odd(b"w\xff.png")), ..Default::default() } } },
            Request::Apply { approved: Approved { digest: "ab".into(), request: PlanRequest::Splash { theme: SplashChoice::Staged(staged.clone()) } }, operation: None },
        ] {
            let envelope = Envelope { protocol: 1, lang: None, request };
            let json = serde_json::to_string(&envelope).unwrap();
            assert_eq!(serde_json::from_str::<Envelope>(&json).unwrap(), envelope, "{json}");
        }
        let made = FromImage { splash: staged.clone(), grub: staged, wallpaper: odd(b"w\xff.png") };
        let json = serde_json::to_string(&Event::Made { made: made.clone() }).unwrap();
        let Event::Made { made: back } = serde_json::from_str(&json).unwrap() else { panic!("{json}") };
        assert_eq!(back, made);
    }

    /// Detection, plans and backup records name system files, which may
    /// have names in another encoding (an EFI vendor folder): every path in
    /// them keeps its bytes, and a plan's digest tells such paths apart.
    #[test]
    fn detections_plans_and_records_keep_paths_in_any_encoding() {
        use std::os::unix::ffi::OsStringExt as _;
        use crate::boot::detect::{Grub, GrubSettings, Initramfs, Limine, Loader, Plymouth, Refind};
        use crate::boot::helper::{DirChange, Edit, FileBackup, State};
        use crate::boot::plan::Step;
        let odd = |name: &[u8]| PathBuf::from(std::ffi::OsString::from_vec([b"/boot/efi/EFI/".as_slice(), name].concat()));
        let mut det = Detection::unsupported();
        det.supported = true;
        det.in_use = Some(Loader::Grub);
        det.installed = vec![Loader::Grub, Loader::Limine, Loader::Refind];
        det.grub = Some(Grub { dir: odd(b"grub\xff"), cfg: odd(b"grub\xff/grub.cfg"), defaults: "/etc/default/grub".into(), dropin_dir: Some(odd(b"d\xe9")), mkconfig: "/usr/bin/grub-mkconfig".into(), script_check: None, mkfont: Some(odd(b"mkfont\xff")), efi_full_config: Some(odd(b"v\xe9ndor/grub.cfg")), readable: true, current: GrubSettings::default() });
        det.limine = Some(Limine { esp: odd(b"\xff"), config: odd(b"\xff/limine.conf"), config_seen: true, entry_tool: false, enroll: false, enroll_tool: None, verification: false, shadowed_by: Some(odd(b"\xfe.conf")) });
        det.refind = Some(Refind { dir: odd(b"refind\xff"), conf: odd(b"refind\xff/refind.conf") });
        det.plymouth = Some(Plymouth { themes_dir: odd(b"themes\xff"), set_default: "/usr/bin/plymouth-set-default-theme".into(), current: None, installed: Vec::new(), modules: Vec::new(), initramfs: Some(Initramfs::Dracut(odd(b"dracut\xff"))), in_initramfs: None, splash_on_cmdline: true });
        let record = Record { id: "20261216-101010-menu".into(), created: 1, kind: "menu".into(), what: "x".into(), state: State::Applied, files: vec![FileBackup { path: odd(b"v\xe9ndor/grub.cfg"), existed: true, copy: Some("file-0".into()), after: None, edit: Edit::Whole }], dirs: vec![DirChange { path: odd(b"themes\xff/x"), previous: None }], regenerate: Vec::new() };
        let json = serde_json::to_string(&Event::Status { detection: det.clone(), latest: Some(record.clone()) }).unwrap();
        let Event::Status { detection, latest } = serde_json::from_str(&json).unwrap() else { panic!("{json}") };
        assert_eq!((detection, latest), (det.clone(), Some(record)));
        let steps = |name: &[u8]| vec![
            Step::GrubPreflight { mkconfig: odd(name), check: Some(odd(name)), cfg: odd(name) },
            Step::Backup { path: odd(name) },
            Step::InstallTheme { from: odd(name), to: odd(name), kind: Kind::Grub },
            Step::MakeFont { tool: odd(name), size: 16, font: odd(name), out: odd(name) },
            Step::GrubKeys { file: odd(name), keys: Vec::new() },
            Step::LimineOptions { file: odd(name), options: Vec::new() },
            Step::CopyFile { from: odd(name), to: odd(name) },
            Step::LimineEnroll { tool: odd(name) },
            Step::RefindInclude { file: odd(name), include: "t".into() },
            Step::PlymouthDefault { tool: odd(name), name: "n".into() },
        ];
        let plan = Plan { loader: Some(Loader::Grub), steps: steps(b"a\xff"), notes: Vec::new() };
        let json = serde_json::to_string(&Event::Planned { detection: det.clone(), plan: plan.clone() }).unwrap();
        let Event::Planned { detection, plan: back } = serde_json::from_str(&json).unwrap() else { panic!("{json}") };
        assert_eq!((detection, &back), (det, &plan));
        let other = Plan { steps: steps(b"a\xfe"), ..plan.clone() };
        assert_ne!(plan.digest(), other.digest(), "a different file is a different plan");
        // A path that is UTF-8 is written as before, so digests don't change.
        let plain = Plan { loader: None, steps: vec![Step::Backup { path: "/etc/default/grub".into() }], notes: Vec::new() };
        assert_eq!(serde_json::to_string(&plain.steps).unwrap(), r#"[{"step":"backup","path":"/etc/default/grub"}]"#);
    }

    #[test]
    fn a_detection_survives_the_trip() {
        let det = Detection::unsupported();
        let json = serde_json::to_string(&Event::Status { detection: det.clone(), latest: None }).unwrap();
        let Event::Status { detection, latest } = serde_json::from_str(&json).unwrap() else { panic!("{json}") };
        assert_eq!((detection, latest), (det, None));
        assert_eq!(Event::Image { width: 2, height: 3 }.payload(), Some(24));
        assert!(picture_size_ok(960, 540) && !picture_size_ok(0, 1) && !picture_size_ok(5000, 10));
    }
}
