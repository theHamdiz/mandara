//! Starts the `mandara-boot-look` companion for one request
//! ([`super::protocol`]) and hands back its answer. Blocking: call on a
//! background thread. Each request is its own short-lived process, so
//! detection, downloads, drawing and planning leave nothing behind in the
//! shell or Studio.

use std::path::Path;
use std::sync::atomic::AtomicBool;
use std::time::Duration;

use image::RgbaImage;
use mandara_i18n::{t, tf};
use mandara_version::companions::BOOT_LOOK;

use super::detect::Detection;
use super::helper::{OpState, Outcome, Record};
use super::image::Options;
use super::plan::{Approved, Plan, Request as PlanRequest, Staged};
use super::protocol::{Envelope, Event, MAX_EVENT_BYTES, MAX_REQUEST_BYTES, Request, SUBCOMMAND, picture_size_ok, rgba_bytes};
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
/// [`ADMIN_DEADLINE`] in minutes, for the message when it passes.
const ADMIN_DEADLINE_MINUTES: u64 = ADMIN_DEADLINE.as_secs() / 60;
/// Time for starting and stopping the companions of one command, and for
/// handing its answer back.
const COMMAND_MARGIN: Duration = Duration::from_secs(60);
/// The longest a `boot` command takes before it answers, its pending
/// result included: `boot apply` detects and plans (one
/// [`QUICK_DEADLINE`] each), waits for the change ([`ADMIN_DEADLINE`]),
/// then up to [`NOTE_GRACE`] for its note. Whoever waits for a command
/// (`mandara msg`) waits at least this long, so a change still running
/// is answered with its id, never a timeout.
pub const LONGEST_COMMAND: Duration = Duration::from_secs(2 * QUICK_DEADLINE.as_secs() + ADMIN_DEADLINE.as_secs() + NOTE_GRACE.as_secs() + COMMAND_MARGIN.as_secs());

/// Whether the companion is installed.
pub fn available() -> bool {
    companion_run::locate(&BOOT_LOOK).is_ok()
}

/// The message shown when it isn't.
pub fn missing_message() -> String {
    companion_run::missing_message(&BOOT_LOOK)
}

/// What became of an apply or a restore.
#[derive(Clone, Debug)]
pub enum Ran {
    Finished(Outcome),
    /// Mandara stopped waiting ([`ADMIN_DEADLINE`]) before it heard, and
    /// the change still runs. The stop reaches only the user's side: once
    /// approved, the root side runs out of the user's reach and finishes
    /// on its own, noted under `op` ([`operation`]).
    Unknown { op: String },
}

/// What became of operation `op` (an apply or a restore that ended as
/// [`Ran::Unknown`]), read from the root side's note without root.
pub fn operation(op: &str) -> OpState {
    super::helper::operation(&super::Sys::real(), op)
}

/// What a change whose outcome isn't known yet says, by what became of it.
pub fn unknown_message(state: &OpState) -> String {
    match state {
        OpState::NotStarted => tf("Mandara stopped waiting after {minutes} minutes, before the change was approved, so nothing was changed.", &[("minutes", &ADMIN_DEADLINE_MINUTES)]),
        OpState::Running => t("The change is still finishing with administrator rights. Its result shows as soon as it is known; start no other change before then.").to_string(),
        OpState::Interrupted => t("The change stopped before it finished, so how this machine boots isn't known: look at the Boot tab before trying again.").to_string(),
        OpState::Finished(outcome) => outcome.message.clone(),
    }
}

/// The request as the companion reads it, refused here when it is larger
/// than the companion accepts (the companion would refuse it anyway).
fn envelope(request: Request) -> Result<Vec<u8>, String> {
    let body = serde_json::to_vec(&Envelope::new(request)).map_err(|e| e.to_string())?;
    if body.len() > MAX_REQUEST_BYTES {
        return Err(tf("This request is too large for {binary}", &[("binary", &BOOT_LOOK.binary)]));
    }
    Ok(body)
}

/// The events a request answered with, pixels with their image.
type Events = Vec<(Event, Option<Vec<u8>>)>;

/// Runs `request` and returns the events.
fn ask(request: Request, deadline: Duration, max_output: usize, cancel: Option<&AtomicBool>, progress: &dyn Fn(f32)) -> Result<Events, String> {
    match ask_in_time(request, deadline, max_output, cancel, progress)? {
        (events, true) => Ok(events),
        (_, false) => Err(companion_run::late_message(&BOOT_LOOK)),
    }
}

/// Runs `request`: its events, and whether it finished before the
/// deadline (if not, the events it wrote before it was stopped).
fn ask_in_time(request: Request, deadline: Duration, max_output: usize, cancel: Option<&AtomicBool>, progress: &dyn Fn(f32)) -> Result<(Events, bool), String> {
    let program = companion_run::locate(&BOOT_LOOK)?;
    let body = envelope(request)?;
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
        Ok(Finish::Done) => Ok((events, true)),
        Ok(Finish::Cancelled) => Err(t("Cancelled").into()),
        Ok(Finish::OutOfTime) => Ok((events, false)),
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

/// What this machine boots with, and the newest apply Restore can still
/// undo. Every backup is listed from the backup folder itself
/// ([`super::helper::records`], readable without root).
pub fn status() -> Result<(Detection, Option<Record>), String> {
    one(Request::Status, QUICK_DEADLINE, None, &quiet, |e| match e {
        Event::Status { detection, latest } => Some((detection, latest)),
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

/// How long a change that isn't noted yet is looked for after Mandara
/// stopped waiting: an approval given just then starts the root side,
/// which notes the change at once.
const NOTE_GRACE: Duration = Duration::from_secs(10);
/// How often it is looked for meanwhile.
const NOTE_POLL: Duration = Duration::from_millis(250);

/// Runs an apply or a restore noted as `op` by the root side.
fn admin(request: Request, op: String) -> Result<Ran, String> {
    let (events, in_time) = match ask_in_time(request, ADMIN_DEADLINE, MAX_EVENT_BYTES, None, &quiet) {
        Ok(answer) => answer,
        // Stopped in the middle (a crash, a cut answer): once approved, the
        // root side runs on out of reach, so its note decides.
        Err(e) => return settle(&op, operation(&op), Err(e)),
    };
    // An outcome written before the stop is the answer.
    if let Some(outcome) = events.into_iter().find_map(|(event, _)| match event {
        Event::Outcome { outcome } => Some(outcome),
        _ => None,
    }) {
        return Ok(Ran::Finished(outcome));
    }
    if in_time {
        return settle(&op, operation(&op), Err(format!("{}: no answer", BOOT_LOOK.binary)));
    }
    // Out of time. The stop ended the approval prompt if it was still
    // open (it runs as you until approved): unless the change is noted
    // soon, it never started.
    let started = std::time::Instant::now();
    let state = loop {
        let state = operation(&op);
        if !matches!(state, OpState::NotStarted) || started.elapsed() >= NOTE_GRACE {
            break state;
        }
        std::thread::sleep(NOTE_POLL);
    };
    settle(&op, state, Ok(Ran::Finished(Outcome { ok: false, backup: None, message: unknown_message(&OpState::NotStarted), plan: None })))
}

/// What a change that ended without an answer amounts to, by its note;
/// `unnoted`: what it is when nothing was noted.
fn settle(op: &str, state: OpState, unnoted: Result<Ran, String>) -> Result<Ran, String> {
    match state {
        OpState::NotStarted => unnoted,
        OpState::Running => Ok(Ran::Unknown { op: op.to_string() }),
        OpState::Interrupted => Err(unknown_message(&OpState::Interrupted)),
        OpState::Finished(outcome) => Ok(Ran::Finished(outcome)),
    }
}

/// Applies what you approved (one approval; the root side checks the plan
/// again).
pub fn apply(approved: &Approved) -> Result<Ran, String> {
    let op = super::helper::new_op();
    admin(Request::Apply { approved: approved.clone(), operation: Some(op.clone()) }, op)
}

/// Undoes the apply backed up as `id`.
pub fn restore(id: &str) -> Result<Ran, String> {
    let op = super::helper::new_op();
    admin(Request::Restore { id: id.into(), operation: Some(op.clone()) }, op)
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
            // Exactly the picture asked for, or none.
            (Event::Image { width: w, height: h }, Some(pixels)) if (w, h) == (width, height) => return Ok(RgbaImage::from_raw(w, h, pixels)),
            (Event::Image { width: w, height: h }, _) => return Err(format!("{}: drew a {w}×{h} picture, not {width}×{height}", BOOT_LOOK.binary)),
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

    /// Every boot command answers within [`LONGEST_COMMAND`], an apply
    /// still running past its wait included (detection, planning, the
    /// wait, the note's grace and its last look).
    #[test]
    fn every_command_answers_within_the_longest_wait() {
        let apply = 2 * QUICK_DEADLINE + ADMIN_DEADLINE + NOTE_GRACE + NOTE_POLL;
        for longest in [apply, DOWNLOAD_DEADLINE, DRAW_DEADLINE + QUICK_DEADLINE] {
            assert!(LONGEST_COMMAND > longest, "{longest:?}");
        }
        assert!(LONGEST_COMMAND - apply >= Duration::from_secs(30), "time is left to answer");
    }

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
        // A stage replacement's journal holds the previous stage: never swept.
        std::fs::create_dir_all(env.root.join("transaction/0")).unwrap();
        sweep_leftovers(&env, |_| false);
        sweep_leftovers(&env, |pid| pid == 42);
        assert!(!env.root.join("unpack-42-1").exists() && env.root.join("unpack-421-1").exists() && env.root.join("unpack-x-1").exists());
        assert!(!env.downloads().join(".download-42-7.part").exists() && env.downloads().join(".download-43-7.part").exists());
        assert!(env.downloads().join(".download-42-7.tar").exists(), "only half-downloaded archives");
        // Those of companions that are gone; a live process's stay.
        let me = std::process::id();
        std::fs::create_dir_all(env.root.join(format!("unpack-{me}-1"))).unwrap();
        sweep_leftovers(&env, companion_run::gone);
        assert!(env.root.join(format!("unpack-{me}-1")).exists());
        sweep_leftovers(&env, |_| true);
        assert!(env.root.join("transaction/0").exists(), "the journal survives every sweep");
    }

    /// The request carries the caller's language, and one larger than the
    /// companion reads is refused before anything starts.
    /// A change that ended without an answer is what its note says: still
    /// running, cut short, finished, or (with no note) what it was asked.
    #[test]
    fn a_change_without_an_answer_is_what_its_note_says() {
        let unnoted = || Err::<Ran, String>("crashed".into());
        assert_eq!(settle("19a2b3c4-01", OpState::NotStarted, unnoted()).unwrap_err(), "crashed");
        assert!(matches!(settle("19a2b3c4-01", OpState::Running, unnoted()), Ok(Ran::Unknown { op }) if op == "19a2b3c4-01"));
        assert_eq!(settle("19a2b3c4-01", OpState::Interrupted, unnoted()).unwrap_err(), unknown_message(&OpState::Interrupted));
        let done = Outcome { ok: true, backup: Some("20261216-101010-menu".into()), message: "done".into(), plan: None };
        assert!(matches!(settle("19a2b3c4-01", OpState::Finished(done), unnoted()), Ok(Ran::Finished(o)) if o.backup.as_deref() == Some("20261216-101010-menu")));
    }

    #[test]
    fn requests_carry_the_language_and_stay_within_the_bound() {
        let body = mandara_i18n::with_language(Some(mandara_i18n::Lang::Fr), || envelope(Request::Status)).unwrap();
        let sent: Envelope = serde_json::from_slice(&body).unwrap();
        let expected = if mandara_i18n::packs::is_available(mandara_i18n::Lang::Fr) { "fr" } else { "en" };
        assert_eq!((sent.lang.as_deref(), sent.request), (Some(expected), Request::Status));
        let huge = Request::Import { source: "x".repeat(MAX_REQUEST_BYTES), confirmed_unverified: false };
        assert!(envelope(huge).unwrap_err().contains("too large"));
    }

    #[test]
    fn a_missing_companion_says_where_to_install_it() {
        let message = mandara_i18n::with_language(Some(mandara_i18n::Lang::En), missing_message);
        assert!(message.contains("mandara-boot-look") && message.contains("mandara companion install boot-look") && message.contains("Themes → Boot"), "{message}");
    }
}
