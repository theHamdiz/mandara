//! Starts the `mandara-boot-look` companion for one request
//! ([`super::protocol`]) and hands back its answer. Blocking: call on a
//! background thread. Each request is its own short-lived process, so
//! detection, downloads, drawing and planning leave nothing behind in the
//! shell or Studio.

use std::path::Path;
use std::sync::atomic::AtomicBool;
use std::time::Duration;

use image::RgbaImage;
use mandara_i18n::t;
use mandara_version::companions::BOOT_LOOK;

use super::detect::Detection;
use super::helper::{Outcome, Record};
use super::image::Options;
use super::plan::{Approved, Plan, Request as PlanRequest, Staged};
use super::protocol::{Envelope, Event, MAX_EVENT_BYTES, Request, SUBCOMMAND, picture_size_ok, rgba_bytes};
use super::stage::{FromImage, Imported};
use super::theme::Kind;
use crate::companion_run::{self, Finish, Message, Run};

/// Detection, planning and pictures.
const QUICK_DEADLINE: Duration = Duration::from_secs(60);
/// Downloads and imports (a catalog archive is at most 64 MiB).
const DOWNLOAD_DEADLINE: Duration = Duration::from_secs(20 * 60);
/// "Use my image": three pictures drawn at screen size.
const DRAW_DEADLINE: Duration = Duration::from_secs(3 * 60);
/// Apply and restore wait for your approval, then rebuild the menu or the
/// initramfs.
const ADMIN_DEADLINE: Duration = Duration::from_secs(30 * 60);

/// Whether the companion is installed.
pub fn available() -> bool {
    companion_run::locate(&BOOT_LOOK).is_ok()
}

/// The message shown when it isn't.
pub fn missing_message() -> String {
    companion_run::missing_message(&BOOT_LOOK)
}

/// Runs `request` and returns the events, pixels with their image.
fn ask(request: Request, deadline: Duration, max_output: usize, cancel: Option<&AtomicBool>, progress: &dyn Fn(f32)) -> Result<Vec<(Event, Option<Vec<u8>>)>, String> {
    let program = companion_run::locate(&BOOT_LOOK)?;
    let body = serde_json::to_vec(&Envelope { protocol: BOOT_LOOK.protocol, request }).map_err(|e| e.to_string())?;
    let mut events = Vec::new();
    let mut pending: Option<Event> = None;
    let mut error = None;
    let env = super::stage::Env::current();
    let sweep = |pid: u32| sweep_leftovers(&env, |owner| owner == pid);
    let finish = companion_run::run(Run { companion: &BOOT_LOOK, program: &program, args: &[SUBCOMMAND], request: &body, deadline, max_output, cancel, leftovers: Some(&sweep) }, |message| match message {
        Message::Line(line) => match serde_json::from_slice::<Event>(line).map_err(|e| format!("{}: {e}", BOOT_LOOK.binary))? {
            Event::Error { message } => {
                error = Some(message);
                Ok(None)
            }
            Event::Progress { done } => {
                progress(done);
                Ok(None)
            }
            event => match event.payload() {
                Some(size) => {
                    pending = Some(event);
                    Ok(Some(size))
                }
                None => {
                    events.push((event, None));
                    Ok(None)
                }
            },
        },
        Message::Payload(bytes) => match pending.take() {
            Some(event) => {
                events.push((event, Some(bytes)));
                Ok(None)
            }
            None => Err(format!("{}: unexpected data", BOOT_LOOK.binary)),
        },
    });
    match finish {
        _ if error.is_some() => Err(error.unwrap_or_default()),
        Ok(Finish::Done) => Ok(events),
        Ok(Finish::Cancelled) => Err(t("Cancelled").into()),
        Err(e) => Err(e),
    }
}

/// The pid in `name` after `prefix` (`<prefix><pid>-…`).
fn owner(name: &str, prefix: &str) -> Option<u32> {
    name.strip_prefix(prefix)?.split_once('-')?.0.parse().ok()
}

/// Removes the unpack folders and half-downloaded archives of the
/// companions `pick` picks by pid: one that was stopped, or every one that
/// is gone (it died with an earlier caller, or crashed).
fn sweep_leftovers(env: &super::stage::Env, pick: impl Fn(u32) -> bool) {
    for entry in std::fs::read_dir(&env.root).into_iter().flatten().flatten() {
        if entry.file_name().to_str().and_then(|n| owner(n, "unpack-")).is_some_and(&pick) && entry.file_type().is_ok_and(|t| t.is_dir()) {
            let _ = std::fs::remove_dir_all(entry.path());
        }
    }
    for entry in std::fs::read_dir(env.downloads()).into_iter().flatten().flatten() {
        let name = entry.file_name();
        let Some(name) = name.to_str() else { continue };
        if name.ends_with(".part") && owner(name, crate::theme_pkg::DOWNLOAD_PREFIX).is_some_and(&pick) && entry.file_type().is_ok_and(|t| t.is_file()) {
            let _ = std::fs::remove_file(entry.path());
        }
    }
}

/// Before a download or an import: what companions that are gone left.
fn sweep_orphans() {
    sweep_leftovers(&super::stage::Env::current(), companion_run::gone);
}


/// The single answer of a request, picked by `pick`.
fn one<T>(request: Request, deadline: Duration, cancel: Option<&AtomicBool>, progress: &dyn Fn(f32), pick: impl Fn(Event) -> Option<T>) -> Result<T, String> {
    ask(request, deadline, MAX_EVENT_BYTES, cancel, progress)?.into_iter().find_map(|(event, _)| pick(event)).ok_or_else(|| format!("{}: no answer", BOOT_LOOK.binary))
}

fn quiet(_: f32) {}

/// What this machine boots with, and the backups Boot look kept (newest
/// first).
pub fn status() -> Result<(Detection, Vec<Record>), String> {
    one(Request::Status, QUICK_DEADLINE, None, &quiet, |e| match e {
        Event::Status { detection, records } => Some((detection, records)),
        _ => None,
    })
}

/// Downloads a catalog theme, checks its pinned SHA-256 and stages it.
pub fn stage_catalog(theme: &str, variant: &str, progress: &dyn Fn(f32), cancel: &AtomicBool) -> Result<Staged, String> {
    sweep_orphans();
    one(Request::StageCatalog { theme: theme.into(), variant: variant.into() }, DOWNLOAD_DEADLINE, Some(cancel), progress, |e| match e {
        Event::Staged { staged } => Some(staged),
        _ => None,
    })
}

/// Stages a theme from an archive, a folder or an https link.
pub fn import(source: &str, confirmed_unverified: bool, cancel: &AtomicBool) -> Result<Imported, String> {
    sweep_orphans();
    one(Request::Import { source: source.into(), confirmed_unverified }, DOWNLOAD_DEADLINE, Some(cancel), &quiet, |e| match e {
        Event::Imported { imported } => Some(imported),
        _ => None,
    })
}

/// Makes the splash, the GRUB theme and the Limine wallpaper from `path`.
pub fn from_image(path: &Path, options: &Options, screen: (u32, u32), menu: (u32, u32)) -> Result<FromImage, String> {
    one(Request::FromImage { path: path.to_path_buf(), options: options.clone(), screen, menu }, DRAW_DEADLINE, None, &quiet, |e| match e {
        Event::Made { made } => Some(made),
        _ => None,
    })
}

/// Detects the machine and builds the plan for `request`.
pub fn plan(request: &PlanRequest) -> Result<(Detection, Plan), String> {
    one(Request::Plan { request: request.clone() }, QUICK_DEADLINE, None, &quiet, |e| match e {
        Event::Planned { detection, plan } => Some((detection, plan)),
        _ => None,
    })
}

/// Applies what you approved (one approval; the root side checks the plan
/// again).
pub fn apply(approved: &Approved) -> Result<Outcome, String> {
    one(Request::Apply { approved: approved.clone() }, ADMIN_DEADLINE, None, &quiet, |e| match e {
        Event::Outcome { outcome } => Some(outcome),
        _ => None,
    })
}

/// Undoes the apply backed up as `id`.
pub fn restore(id: &str) -> Result<Outcome, String> {
    one(Request::Restore { id: id.into() }, ADMIN_DEADLINE, None, &quiet, |e| match e {
        Event::Outcome { outcome } => Some(outcome),
        _ => None,
    })
}

/// The picture a request answered with (`None`: there is none). Setting
/// `cancel` stops the companion at once (a newer picture is wanted).
fn picture(request: Request, width: u32, height: u32, cancel: Option<&AtomicBool>) -> Result<Option<RgbaImage>, String> {
    if !picture_size_ok(width, height) {
        return Err(format!("picture size {width}×{height} is out of range"));
    }
    let events = ask(request, QUICK_DEADLINE, rgba_bytes(width, height) + MAX_EVENT_BYTES, cancel, &quiet)?;
    for (event, pixels) in events {
        match (event, pixels) {
            (Event::Image { width: w, height: h }, Some(pixels)) => return Ok(RgbaImage::from_raw(w, h, pixels)),
            (Event::NoPicture, _) => return Ok(None),
            _ => {}
        }
    }
    Err(format!("{}: no picture", BOOT_LOOK.binary))
}

/// "Use my image" (`path`) drawn as the splash at `width × height`.
pub fn image_preview(path: &Path, options: &Options, width: u32, height: u32, cancel: Option<&AtomicBool>) -> Result<RgbaImage, String> {
    picture(Request::ImagePreview { path: path.to_path_buf(), options: options.clone(), width, height }, width, height, cancel)?.ok_or_else(|| format!("{}: no picture", BOOT_LOOK.binary))
}

/// A theme's own picture drawn to fill `width × height`, if it has one.
pub fn theme_preview(kind: Kind, dir: &Path, width: u32, height: u32, cancel: Option<&AtomicBool>) -> Result<Option<RgbaImage>, String> {
    picture(Request::ThemePreview { kind, dir: dir.to_path_buf(), width, height }, width, height, cancel)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_stopped_companions_leftovers_are_swept() {
        let dir = tempfile::tempdir().unwrap();
        let env = super::super::stage::Env::under(dir.path());
        std::fs::create_dir_all(env.root.join("unpack-42-1/archive")).unwrap();
        std::fs::create_dir_all(env.root.join("unpack-421-1")).unwrap();
        std::fs::create_dir_all(env.root.join("unpack-x-1")).unwrap();
        std::fs::create_dir_all(env.downloads()).unwrap();
        std::fs::write(env.downloads().join(".download-42-7.part"), b"x").unwrap();
        std::fs::write(env.downloads().join(".download-43-7.part"), b"x").unwrap();
        std::fs::write(env.downloads().join(".download-42-7.tar"), b"x").unwrap();
        sweep_leftovers(&env, |pid| pid == 42);
        assert!(!env.root.join("unpack-42-1").exists() && env.root.join("unpack-421-1").exists() && env.root.join("unpack-x-1").exists());
        assert!(!env.downloads().join(".download-42-7.part").exists() && env.downloads().join(".download-43-7.part").exists());
        assert!(env.downloads().join(".download-42-7.tar").exists(), "only half-downloaded archives");
        // Those of companions that are gone; a live process's stay.
        let me = std::process::id();
        std::fs::create_dir_all(env.root.join(format!("unpack-{me}-1"))).unwrap();
        sweep_leftovers(&env, companion_run::gone);
        assert!(env.root.join(format!("unpack-{me}-1")).exists());
    }

    #[test]
    fn a_missing_companion_says_where_to_install_it() {
        let message = mandara_i18n::with_language(Some(mandara_i18n::Lang::En), missing_message);
        assert!(message.contains("mandara-boot-look") && message.contains("mandara companion install boot-look") && message.contains("Themes → Boot"), "{message}");
    }
}
