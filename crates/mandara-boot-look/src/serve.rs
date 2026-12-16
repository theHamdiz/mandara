//! `mandara-boot-look serve`: one request from the shell
//! ([`mandara_services::boot::protocol`]). The request is read from
//! standard input (bounded), the answer written to standard output as JSON
//! lines, pixels raw after their [`Event::Image`]. Cancellation is the
//! shell killing this process; it then sweeps this process's unpack
//! folders and half-downloaded archive.

use std::io::{Read, Write};
use std::path::Path;
use std::sync::atomic::AtomicBool;

use mandara_services::boot::protocol::{Envelope, Event, MAX_REQUEST_BYTES, Request, picture_size_ok};
use mandara_version::companions::BOOT_LOOK;

use crate::image;
use crate::plan::Approved;
use crate::stage::{self, Env};
use crate::theme::{self, Kind};
use crate::{Sys, catalog, detect, helper};

/// Serves one request from `input` to `output`. An error the request
/// itself caused is answered as an [`Event::Error`] and returned.
pub fn serve(input: impl Read, output: impl Write) -> Result<(), String> {
    serve_with(input, output, &Env::current(), &Host::real())
}

/// What the answers come from: the real system, or a fixture in tests.
pub struct Host {
    sys: Sys,
    /// Runs `admin <args>` as root.
    admin: Box<dyn Fn(&[&str]) -> Result<helper::Outcome, String>>,
}

impl Host {
    pub fn real() -> Self {
        Self { sys: Sys::real(), admin: Box::new(stage::run_admin) }
    }

    fn detection(&self) -> detect::Detection {
        if self.sys.is_real() { detect::detect_now() } else { detect::detect(&self.sys) }
    }
}

fn serve_with(input: impl Read, mut output: impl Write, env: &Env, host: &Host) -> Result<(), String> {
    let result = read(input).and_then(|envelope| answer(envelope.request, &mut output, env, host));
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
    if envelope.protocol != BOOT_LOOK.protocol {
        return Err(format!("protocol {} is not {}", envelope.protocol, BOOT_LOOK.protocol));
    }
    Ok(envelope)
}

fn line(output: &mut impl Write, event: &Event) -> std::io::Result<()> {
    serde_json::to_writer(&mut *output, event)?;
    output.write_all(b"\n")
}

fn answer(request: Request, output: &mut impl Write, env: &Env, host: &Host) -> Result<(), String> {
    let io = |e: std::io::Error| e.to_string();
    // Never cancelled from here: the shell stops this process.
    let never = AtomicBool::new(false);
    let event = match request {
        Request::Status => Event::Status { detection: host.detection(), records: helper::records(&host.sys) },
        Request::StageCatalog { theme, variant } => {
            let (t, v) = catalog::find(&theme).and_then(|t| Some((t, t.variants.iter().find(|v| v.id == variant)?))).ok_or_else(|| format!("unknown boot theme {theme}/{variant}"))?;
            let failed = std::cell::Cell::new(None);
            let shared = std::cell::RefCell::new(&mut *output);
            let report = |done: f32| {
                let mut out = shared.borrow_mut();
                if let Err(e) = line(&mut *out, &Event::Progress { done }).and_then(|()| out.flush()) {
                    failed.set(Some(e.to_string()));
                }
            };
            let staged = stage::stage_catalog(t, v, env, &report, &never)?;
            if let Some(e) = failed.take() {
                return Err(e);
            }
            Event::Staged { staged }
        }
        Request::Import { source, confirmed_unverified } => Event::Imported { imported: stage::import(&source, env, confirmed_unverified, &never)? },
        Request::FromImage { path, options, screen, menu } => {
            let made = stage::from_image(&path, &options, screen, menu, env)?;
            stage::remember_image(env, &path);
            Event::Made { made }
        }
        Request::Plan { request } => {
            let detection = host.detection();
            let plan = crate::plan::build(&detection, &request, None)?;
            Event::Planned { detection, plan }
        }
        Request::Apply { approved } => Event::Outcome { outcome: apply(&approved, env, host)? },
        Request::Restore { id } => {
            if !(id == "latest" || helper::valid_id(&id)) {
                return Err(format!("{id:?} isn't a backup"));
            }
            Event::Outcome { outcome: (host.admin)(&["restore", &id])? }
        }
        Request::ImagePreview { path, options, width, height } => {
            if !picture_size_ok(width, height) {
                return Err(format!("picture size {width}×{height} is out of range"));
            }
            let src = image::load(&path)?;
            return picture(output, &image::preview(&src, &options, (width, height)));
        }
        Request::ThemePreview { kind, dir, width, height } => {
            if !picture_size_ok(width, height) {
                return Err(format!("picture size {width}×{height} is out of range"));
            }
            return match theme_picture(kind, &dir, (width, height)) {
                Some(img) => picture(output, &img),
                None => line(output, &Event::NoPicture).map_err(io),
            };
        }
    };
    line(output, &event).map_err(io)
}

/// Writes the approved request for the root side, runs it and removes it.
fn apply(approved: &Approved, env: &Env, host: &Host) -> Result<helper::Outcome, String> {
    approved.request.validate()?;
    let path = stage::write_request(env, approved)?;
    let out = (host.admin)(&["apply", &path.display().to_string()]);
    let _ = std::fs::remove_file(&path);
    out
}

fn picture(output: &mut impl Write, img: &::image::RgbaImage) -> Result<(), String> {
    let io = |e: std::io::Error| e.to_string();
    line(output, &Event::Image { width: img.width(), height: img.height() }).map_err(io)?;
    output.write_all(img.as_raw()).map_err(io)
}

/// A theme's own picture drawn to fill `size`: a picture of the whole
/// screen covers it; a splash element sits on the dark screen it is drawn
/// on.
fn theme_picture(kind: Kind, dir: &Path, (w, h): (u32, u32)) -> Option<::image::RgbaImage> {
    let pick = theme::preview(kind, dir)?;
    let mut reader = ::image::ImageReader::open(&pick.file).ok()?.with_guessed_format().ok()?;
    let mut limits = ::image::Limits::default();
    limits.max_alloc = Some(256 << 20);
    reader.limits(limits);
    let src = image::Source::Raster(reader.decode().ok()?.into_rgba8());
    Some(match pick.screen {
        false => {
            let mut canvas = ::image::RgbaImage::from_pixel(w, h, ::image::Rgba([0, 0, 0, u8::MAX]));
            let frame = src.fit(w as f32 * 0.6, h as f32 * 0.6);
            ::image::imageops::overlay(&mut canvas, &frame, (i64::from(w) - i64::from(frame.width())) / 2, (i64::from(h) - i64::from(frame.height())) / 2);
            canvas
        }
        true => src.cover(w, h),
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::image::Options;
    use crate::plan::{Request as PlanRequest, SplashChoice, Staged};

    fn ask(request: Request, env: &Env, host: &Host) -> (Result<(), String>, Vec<u8>) {
        let body = serde_json::to_vec(&Envelope { protocol: BOOT_LOOK.protocol, request }).unwrap();
        let mut out = Vec::new();
        let result = serve_with(body.as_slice(), &mut out, env, host);
        (result, out)
    }

    fn events(out: &[u8]) -> Vec<Event> {
        out.split(|b| *b == b'\n').filter(|l| !l.is_empty()).map(|l| serde_json::from_slice(l).unwrap()).collect()
    }

    fn fixture_host(root: &Path) -> Host {
        Host { sys: Sys::under(root), admin: Box::new(|args| Ok(helper::Outcome { ok: true, backup: None, message: args.join(" "), plan: None })) }
    }

    #[test]
    fn status_and_plans_come_from_the_detected_system() {
        let dir = tempfile::tempdir().unwrap();
        crate::detect::tests::arch_grub(dir.path(), true);
        let env = Env::under(&dir.path().join("cache"));
        let host = fixture_host(dir.path());
        let (result, out) = ask(Request::Status, &env, &host);
        result.unwrap();
        let [Event::Status { detection, records }] = &events(&out)[..] else { panic!("{}", String::from_utf8_lossy(&out)) };
        assert_eq!((detection.clone(), records.len()), (detect::detect(&host.sys), 0));
        // A plan for a theme that was never staged is refused with a reason.
        let staged = Staged { name: "mandara-missing".into(), dir: env.stage(Kind::Plymouth).join("mandara-missing"), include: None };
        let (result, out) = ask(Request::Plan { request: PlanRequest::Splash { theme: SplashChoice::Staged(staged) } }, &env, &host);
        let events = events(&out);
        assert!(matches!(&events[..], [Event::Planned { .. }] | [Event::Error { .. }]), "{events:?}");
        assert_eq!(result.is_ok(), matches!(events[0], Event::Planned { .. }));
    }

    #[test]
    fn apply_hands_the_request_to_the_root_side_and_removes_it() {
        let dir = tempfile::tempdir().unwrap();
        let env = Env::under(dir.path());
        let staged = Staged { name: "mandara-splash".into(), dir: env.stage(Kind::Plymouth).join("mandara-splash"), include: None };
        let approved = Approved { digest: "0123456789abcdef".repeat(4), request: PlanRequest::Splash { theme: SplashChoice::Staged(staged) } };
        let seen = std::rc::Rc::new(std::cell::RefCell::new(Vec::new()));
        let log = seen.clone();
        let host = Host { sys: Sys::under(dir.path()), admin: Box::new(move |args| {
            let file = std::path::PathBuf::from(args[1]);
            log.borrow_mut().push((args[0].to_string(), serde_json::from_slice::<Approved>(&std::fs::read(&file).unwrap()).unwrap(), file));
            Ok(helper::Outcome { ok: true, backup: Some("20261216-101010-splash".into()), message: "done".into(), plan: None })
        }) };
        let (result, out) = ask(Request::Apply { approved: approved.clone() }, &env, &host);
        result.unwrap();
        let [Event::Outcome { outcome }] = &events(&out)[..] else { panic!() };
        assert!(outcome.ok);
        {
            let seen = seen.borrow();
            assert_eq!((seen[0].0.as_str(), &seen[0].1), ("apply", &approved));
            assert!(!seen[0].2.exists(), "the request is removed after the root side ran");
        }
        let (result, out) = ask(Request::Restore { id: "../etc".into() }, &env, &host);
        assert!(result.is_err() && matches!(events(&out)[..], [Event::Error { .. }]));
        // A digest that isn't a SHA-256 never names a file, and the root
        // side isn't asked.
        for digest in ["", "ab", "../../../../etc/passwd", "é".repeat(32).as_str(), "0123456789ABCDEF".repeat(4).as_str(), "0123456789abcdef".repeat(5).as_str()] {
            let bad = Approved { digest: digest.into(), request: approved.request.clone() };
            let (result, out) = ask(Request::Apply { approved: bad }, &env, &host);
            assert!(result.is_err() && matches!(events(&out)[..], [Event::Error { .. }]), "{digest:?}");
        }
        assert_eq!(seen.borrow().len(), 1, "the root side was never started again");
        assert!(std::fs::read_dir(env.requests()).unwrap().next().is_none(), "no request file was written");
    }

    #[test]
    fn pictures_come_at_the_size_asked_for() {
        let dir = tempfile::tempdir().unwrap();
        let env = Env::under(dir.path());
        let host = fixture_host(dir.path());
        let logo = dir.path().join("logo.png");
        ::image::RgbaImage::from_pixel(64, 32, ::image::Rgba([200, 30, 30, 255])).save(&logo).unwrap();
        let (result, out) = ask(Request::ImagePreview { path: logo.clone(), options: Options::default(), width: 320, height: 180 }, &env, &host);
        result.unwrap();
        let at = out.iter().position(|b| *b == b'\n').unwrap();
        let Event::Image { width, height } = serde_json::from_slice(&out[..at]).unwrap() else { panic!() };
        assert_eq!((width, height, out.len() - at - 1), (320, 180, 320 * 180 * 4));
        let expected = image::preview(&image::load(&logo).unwrap(), &Options::default(), (320, 180));
        assert_eq!(&out[at + 1..], expected.as_raw().as_slice(), "the same pixels Studio drew itself");
        // A folder with no picture answers so; sizes are bounded.
        let (result, out) = ask(Request::ThemePreview { kind: Kind::Grub, dir: dir.path().join("none"), width: 64, height: 36 }, &env, &host);
        result.unwrap();
        assert!(matches!(events(&out)[..], [Event::NoPicture]));
        let (result, _) = ask(Request::ImagePreview { path: logo, options: Options::default(), width: 0, height: 9000 }, &env, &host);
        assert!(result.is_err());
    }

    #[test]
    fn bad_requests_are_answered_with_an_error() {
        let env = Env::under(Path::new("/nonexistent"));
        let host = fixture_host(Path::new("/nonexistent"));
        for body in [b"{".to_vec(), br#"{"protocol":99,"op":"status"}"#.to_vec(), vec![b' '; MAX_REQUEST_BYTES + 1]] {
            let mut out = Vec::new();
            assert!(serve_with(body.as_slice(), &mut out, &env, &host).is_err());
            assert!(matches!(events(&out)[..], [Event::Error { .. }]));
        }
        let (result, _) = ask(Request::StageCatalog { theme: "no-such".into(), variant: "x".into() }, &env, &host);
        assert!(result.is_err());
    }
}
