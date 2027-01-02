//! What the person hands a plugin themself: files they choose (`files.pick`),
//! the part of the screen they drag over (`screen.capture`), the picture they
//! copied (`clipboard.image`, `clipboard.read`), and what the plugin may then do with a picture
//! (`pictures`, `clipboard.write` `picture`).
//!
//! A plugin gets handles, sizes and a file's own name, never a path, and only
//! after the person picked: nothing is captured or opened before that, and
//! nothing but the selected part ever leaves the frozen screen. Pictures are
//! decoded one at a time on a worker, for all plugins together.

// AI agents: follow the rules for plugin code in docs/performance.md.

use std::cell::RefCell;
use std::path::{Path, PathBuf};
use std::sync::Arc;

use gpui::App;
use mandara_i18n::{t, tf};
use mandara_plugins::extension::{Capability, MAX_PRIVATE_PICTURE_BYTES};
use mandara_plugins::wasm::{ImageOrigin, PrivatePicture, Request, is_image};
use mandara_services::plugin_files::{self, Folder, ScopedFiles as _};
use mandara_services::plugin_pictures as pictures;
use serde_json::{Map, Value, json};

use super::aside::{self, Over};
use super::shell::known_name;
use super::{deliver, issue, live_access, loaded, text};

/// Files one dialog hands over at once.
const MAX_FILES: usize = 32;
/// Types a plugin may ask for, and how long each may be.
const MAX_TYPES: usize = 16;
const MAX_TYPE: usize = 64;
/// Longest name suggested for a file to save.
const MAX_FILE_NAME: usize = 120;
/// Picture work waiting, for every plugin together.
const MAX_QUEUED: usize = 32;
/// Sides of the pixels a plugin gets when it names none.
const PIXELS_SIDE: u64 = 512;

type Work = Box<dyn FnOnce() -> Result<Made, String> + Send>;

/// What a worker made for a request.
pub(super) enum Made {
    Reply(Value),
    /// A picture of the plugin's own, and what else to tell about it.
    Picture { file: Arc<PrivatePicture>, about: Map<String, Value> },
}

struct Job {
    plugin: String,
    id: u64,
    capability: Capability,
    work: Work,
}

thread_local! {
    static QUEUE: RefCell<super::queue::Queue<Job, 1, MAX_QUEUED>> = const { RefCell::new(super::queue::Queue::new()) };
}

pub(super) fn run(plugin: &str, r: &Request, cx: &mut App) -> Option<Result<Value, String>> {
    let done = match (&r.capability, r.operation.as_str()) {
        (Capability::FilesPick, "open") => open_files(plugin, r, cx),
        (Capability::FilesPick, "read") => read_file(plugin, r, cx),
        (Capability::FilesPick, "save") => save_file(plugin, r, cx),
        (Capability::ScreenCapture, _) => capture(plugin, r, cx),
        (Capability::ClipboardImage, _) => copied(plugin, r, cx),
        (Capability::ClipboardRead, _) => copied_text(plugin, r, cx),
        (Capability::ClipboardWrite, _) => copy(plugin, r, cx),
        (Capability::Pictures, _) => picture_work(plugin, r, cx),
        _ => Err("unknown operation".into()),
    };
    done.err().map(Err)
}

/// Plugin `plugin` cancelled these, or unloaded (`None`): queued work goes.
pub(super) fn stop(plugin: &str, ids: Option<&[u64]>) {
    QUEUE.with_borrow_mut(|q| q.retain(|job| job.plugin != plugin || ids.is_some_and(|ids| !ids.contains(&job.id))));
}

// ── The worker ───────────────────────────────────────────────────────────

/// Queues `work` for request `id`; its answer goes to the plugin.
pub(super) fn work(plugin: &str, id: u64, capability: Capability, work: impl FnOnce() -> Result<Made, String> + Send + 'static, cx: &mut App) -> Result<(), String> {
    let job = Job { plugin: plugin.to_string(), id, capability, work: Box::new(work) };
    QUEUE.with_borrow_mut(|q| q.push(job)).map_err(|_| "too many pictures are waiting")?;
    pump(cx);
    Ok(())
}

/// Whether someone still waits for request `id`, and may have it.
fn wanted(plugin: &str, id: u64, capability: &Capability, cx: &App) -> bool {
    live_access(plugin, cx).is_some_and(|access| access.allows(capability)) && loaded(plugin).is_some_and(|p| p.borrow().as_ref().is_some_and(|p| p.is_open(id)))
}

/// Whether request `id` goes on: someone still waits for it, and may. Asked
/// before each step of it and before its answer. While the screen is locked
/// it ends here, and the plugin is told.
fn goes_on(plugin: &str, id: u64, capability: &Capability, cx: &mut App) -> bool {
    if !wanted(plugin, id, capability, cx) {
        return false;
    }
    let locked = crate::lock::is_locked();
    if locked {
        deliver(plugin, id, Err("the screen is locked".into()), cx);
    }
    !locked
}

fn pump(cx: &mut App) {
    while let Some(job) = QUEUE.with_borrow_mut(super::queue::Queue::next_job) {
        if !goes_on(&job.plugin, job.id, &job.capability, cx) {
            QUEUE.with_borrow_mut(super::queue::Queue::complete);
            continue;
        }
        let Job { plugin, id, capability, work } = job;
        cx.spawn(async move |cx| {
            let made = mandara_services::runtime::unblock(move || mandara_plugins::guard("plugin picture", work).unwrap_or_else(|| Err("the picture couldn't be read".into()))).await;
            cx.update(|cx| {
                QUEUE.with_borrow_mut(super::queue::Queue::complete);
                // A picture nobody waits for is deleted here.
                if goes_on(&plugin, id, &capability, cx) {
                    let reply = made.and_then(|made| reply(&plugin, &capability, made));
                    deliver(&plugin, id, reply, cx);
                }
                mandara_services::memory::request_trim();
                pump(cx);
            });
        })
        .detach();
    }
}

fn reply(plugin: &str, capability: &Capability, made: Made) -> Result<Value, String> {
    match made {
        Made::Reply(value) => Ok(value),
        Made::Picture { file, mut about } => {
            let handle = issue(plugin, file.path().to_path_buf(), ImageOrigin::Private(capability.clone(), file)).ok_or("no image handles are left")?;
            about.insert("picture".into(), handle.into());
            Ok(about.into())
        }
    }
}

/// Keeps `picture` for a plugin, with its size and, when `codes` are wanted,
/// what the codes on it say.
pub(super) fn kept(picture: &image::RgbaImage, codes: bool) -> Result<Made, String> {
    let mut about = Map::new();
    about.insert("width".into(), picture.width().into());
    about.insert("height".into(), picture.height().into());
    if codes {
        about.insert("codes".into(), found(&pictures::codes(&image::imageops::grayscale(picture))));
    }
    let (path, bytes) = pictures::keep(picture)?;
    let file = PrivatePicture::new(path, bytes);
    if bytes > MAX_PRIVATE_PICTURE_BYTES {
        return Err("the picture is too large".into());
    }
    Ok(Made::Picture { file, about })
}

/// Codes as a plugin gets them.
pub(super) fn found(codes: &[String]) -> Value {
    codes.iter().map(|text| json!({ "format": "qr", "text": text })).collect()
}

fn asks(payload: &Map<String, Value>, what: &str) -> bool {
    payload.get(what).and_then(Value::as_bool).unwrap_or(false)
}

/// The answer when the person picked nothing.
fn cancelled() -> Value {
    json!({ "cancelled": true })
}

// ── Files ────────────────────────────────────────────────────────────────

/// A file dialog's filter for the `types` a plugin asks for: MIME types
/// (`image/*`, `text/plain`) and endings (`.csv`).
fn filter(payload: &Map<String, Value>) -> Result<Option<(String, Vec<String>)>, String> {
    let Some(types) = payload.get("types") else { return Ok(None) };
    let types: Vec<&str> = types.as_array().map(|a| a.iter().filter_map(Value::as_str).collect()).unwrap_or_default();
    let word = |s: &str| s.starts_with(|c: char| c.is_ascii_alphanumeric()) && s.bytes().all(|b| b.is_ascii_alphanumeric() || matches!(b, b'.' | b'+' | b'-' | b'_'));
    let valid = |s: &&str| {
        s.len() <= MAX_TYPE
            && match s.split_once('/') {
                Some((kind, sort)) => word(kind) && (sort == "*" || word(sort)),
                None => s.strip_prefix('.').is_some_and(word),
            }
    };
    if types.is_empty() || types.len() > MAX_TYPES || !types.iter().all(valid) {
        return Err(format!("`types` is 1 to {MAX_TYPES} of these: a MIME type such as \"image/*\", an ending such as \".csv\""));
    }
    let name = if types.iter().all(|s| s.starts_with("image/")) { t("Images").to_string() } else { types.join(", ") };
    Ok(Some((name, types.iter().map(|s| if s.starts_with('.') { format!("*{s}") } else { (*s).to_string() }).collect())))
}

/// Opens a file dialog with the plugin's panel out of its way. `show` runs
/// on a thread of its own: the dialog can stay open for long.
fn dialog<T: Send + 'static>(plugin: &str, id: u64, show: impl FnOnce() -> Result<T, String> + Send + 'static, done: impl FnOnce(&str, Result<T, String>, &mut App) + 'static, cx: &mut App) -> Result<(), String> {
    let plugin = plugin.to_string();
    let asks = plugin.clone();
    aside::step_aside(&asks, Over::Dialog, cx, move |cx| {
        // (Cancelled while the panel made way.)
        if !goes_on(&plugin, id, &Capability::FilesPick, cx) {
            return aside::come_back(cx);
        }
        let (tx, rx) = async_channel::bounded(1);
        let started = std::thread::Builder::new().name("mandara-plugin-files".into()).spawn(move || {
            let _ = tx.send_blocking(show());
        });
        cx.spawn(async move |cx| {
            let answer = match started {
                Ok(_) => rx.recv().await.unwrap_or_else(|_| Err("the file dialog closed".into())),
                Err(e) => Err(e.to_string()),
            };
            cx.update(|cx| {
                aside::come_back(cx);
                if goes_on(&plugin, id, &Capability::FilesPick, cx) {
                    done(&plugin, answer, cx);
                }
            });
        })
        .detach();
    })
}

/// A chosen file: its name, size and where it really is (a link is followed
/// once, now).
struct Chosen {
    name: String,
    size: u64,
    path: PathBuf,
}

fn chosen(path: &Path) -> Option<Chosen> {
    let real = path.canonicalize().ok()?;
    let about = std::fs::metadata(&real).ok().filter(std::fs::Metadata::is_file)?;
    Some(Chosen { name: path.file_name()?.to_string_lossy().into_owned(), size: about.len(), path: real })
}

fn open_files(plugin: &str, r: &Request, cx: &mut App) -> Result<(), String> {
    let (filter, multiple, id) = (filter(&r.payload)?, asks(&r.payload, "multiple"), r.id);
    let name = known_name(plugin, cx);
    let title = if multiple { tf("Choose files for {plugin}", &[("plugin", &name)]) } else { tf("Choose a file for {plugin}", &[("plugin", &name)]) };
    let show = move || {
        let paths = mandara_services::file_chooser::pick_files(&title, filter, multiple)?;
        Ok(paths.iter().take(if multiple { MAX_FILES } else { 1 }).filter_map(|p| chosen(p)).collect::<Vec<_>>())
    };
    dialog(plugin, id, show, move |plugin, files, cx| {
        let reply = files.and_then(|files| {
            if files.is_empty() {
                return Ok(json!({ "cancelled": true, "files": [] }));
            }
            let files: Option<Vec<Value>> = files.into_iter().map(|f| hand_file(f, |path, origin| issue(plugin, path, origin))).collect();
            files.map(|files| json!({ "files": files })).ok_or_else(|| "no image handles are left".into())
        });
        deliver(plugin, id, reply, cx);
    }, cx)
}

/// A chosen file as the plugin gets it: a picture also as one.
fn hand_file(f: Chosen, mut issue: impl FnMut(PathBuf, ImageOrigin) -> Option<u64>) -> Option<Value> {
    let picture = is_image(&f.path).then(|| issue(f.path.clone(), ImageOrigin::PickedPicture));
    let mut about = json!({ "name": f.name, "size": f.size, "file": issue(f.path, ImageOrigin::PickedFile)? });
    if let Some(picture) = picture {
        about["picture"] = picture?.into();
    }
    Some(about)
}

/// The file or picture behind `handle`, which this plugin's own instance
/// holds and may still use.
fn entry(plugin: &str, payload: &Map<String, Value>, key: &str) -> Result<mandara_plugins::wasm::ImageEntry, String> {
    let handle = payload.get(key).and_then(Value::as_u64).ok_or_else(|| format!("`{key}` is a handle this plugin was given"))?;
    loaded(plugin).and_then(|p| p.borrow().as_ref().and_then(|p| p.image(handle).cloned())).ok_or_else(|| "that handle is no longer available to this plugin".into())
}

fn read_file(plugin: &str, r: &Request, cx: &mut App) -> Result<(), String> {
    let entry = entry(plugin, &r.payload, "file")?;
    if entry.origin != ImageOrigin::PickedFile {
        return Err("that handle is not a file the person chose".into());
    }
    let most = plugin_files::MAX_READ_BYTES as u64;
    let number = |key: &str, default: u64| r.payload.get(key).map_or(Some(default), Value::as_u64);
    let offset = number("offset", 0).ok_or("`offset` is a number of bytes")?;
    let limit = number("limit", most).filter(|n| (4..=most).contains(n)).ok_or_else(|| format!("`limit` is 4 to {most} bytes"))?;
    let as_text = match text(&r.payload, "as").as_str() {
        "" | "base64" => false,
        "text" => true,
        _ => return Err("`as` is \"base64\" or \"text\"".into()),
    };
    work(plugin, r.id, Capability::FilesPick, move || read_part(&entry.path, offset, limit as usize, as_text).map(Made::Reply), cx)
}

fn read_part(path: &Path, offset: u64, limit: usize, as_text: bool) -> Result<Value, String> {
    let (folder, name) = path.parent().zip(path.file_name()).ok_or("the file is gone")?;
    let mut part = Folder::open(folder)?.read(Path::new(name), offset, limit)?;
    let body = if as_text {
        // A part may end inside a character: that one comes with the next.
        if let Err(e) = std::str::from_utf8(&part.bytes)
            && e.error_len().is_none()
            && !part.eof
        {
            part.bytes.truncate(e.valid_up_to());
            part.next_offset = part.offset + part.bytes.len() as u64;
        }
        String::from_utf8(part.bytes).map_err(|_| "the file isn't text (UTF-8)")?
    } else {
        mandara_services::plugin_net::encode_bytes(&part.bytes)
    };
    Ok(json!({ "encoding": if as_text { "text" } else { "base64" }, "body": body, "size": part.size, "offset": part.offset, "next_offset": part.next_offset, "eof": part.eof }))
}

/// A suggested file name without anything that makes it a place.
fn file_name(name: &str) -> Result<String, String> {
    let name: String = name.chars().filter(|c| !mandara_plugins::extension::hidden_char(*c)).collect();
    let name = name.trim();
    if name.is_empty() || name.len() > MAX_FILE_NAME || name.starts_with('.') || name.contains('/') {
        return Err(format!("`name` is a file name of 1 to {MAX_FILE_NAME} bytes, without a folder"));
    }
    Ok(name.to_string())
}

/// What a plugin saves.
enum Content {
    Bytes(Vec<u8>),
    Picture(mandara_plugins::wasm::ImageEntry),
}

fn save_file(plugin: &str, r: &Request, cx: &mut App) -> Result<(), String> {
    let name = file_name(&text(&r.payload, "name"))?;
    let content = match (r.payload.get("text").and_then(Value::as_str), r.payload.get("base64").and_then(Value::as_str), r.payload.contains_key("picture")) {
        (Some(text), None, false) => Content::Bytes(text.as_bytes().to_vec()),
        (None, Some(body), false) => Content::Bytes(mandara_services::plugin_net::decode_bytes(body)?),
        (None, None, true) => Content::Picture(open_picture(plugin, &r.payload)?),
        _ => return Err("give one of `text`, `base64` and `picture`".into()),
    };
    let title = tf("Save a file from {plugin}", &[("plugin", &known_name(plugin, cx))]);
    let id = r.id;
    let show = move || mandara_services::file_chooser::save_file(&title, &name);
    dialog(plugin, id, show, move |plugin, path, cx| {
        let path = match path {
            Ok(Some(path)) => path,
            Ok(None) => return deliver(plugin, id, Ok(cancelled()), cx),
            Err(e) => return deliver(plugin, id, Err(e), cx),
        };
        // Written as work of its own: only if the plugin still may.
        if let Err(e) = work(plugin, id, Capability::FilesPick, move || write(&path, content), cx) {
            deliver(plugin, id, Err(e), cx);
        }
    }, cx)
}

fn write(path: &Path, content: Content) -> Result<Made, String> {
    let bytes = match content {
        Content::Bytes(bytes) => bytes,
        Content::Picture(entry) => pictures::encoded(pictures::open(&entry.path)?, path)?,
    };
    // (The reason names the folder, which the plugin never learns.)
    mandara_config::store::write_atomic(path, &bytes).map_err(|e| {
        tracing::warn!("a plugin's file isn't saved: {e:#}");
        "the file couldn't be saved there"
    })?;
    Ok(Made::Reply(json!({ "saved": true, "name": path.file_name().map(|n| n.to_string_lossy()).unwrap_or_default() })))
}

// ── The screen and the clipboard ─────────────────────────────────────────

fn capture(plugin: &str, r: &Request, cx: &mut App) -> Result<(), String> {
    if crate::lock::is_locked() {
        return Err("the screen is locked".into());
    }
    let (id, codes) = (r.id, asks(&r.payload, "codes"));
    let hint = tf("Drag over what {plugin} may see · Enter gives it the whole screen · Esc cancels", &[("plugin", &known_name(plugin, cx))]);
    let plugin = plugin.to_string();
    let asks = plugin.clone();
    aside::step_aside(&asks, Over::Screen, cx, move |cx| {
        if !goes_on(&plugin, id, &Capability::ScreenCapture, cx) {
            return aside::come_back(cx);
        }
        crate::plugins::screen_pick::pick_region(hint, cx, move |area, cx| {
            aside::come_back(cx);
            if !goes_on(&plugin, id, &Capability::ScreenCapture, cx) {
                return;
            }
            let Some(area) = area else { return deliver(&plugin, id, Ok(cancelled()), cx) };
            if let Err(e) = work(&plugin, id, Capability::ScreenCapture, move || kept(&area, codes), cx) {
                deliver(&plugin, id, Err(e), cx);
            }
        });
    })
}

fn copied(plugin: &str, r: &Request, cx: &mut App) -> Result<(), String> {
    let codes = asks(&r.payload, "codes");
    work(plugin, r.id, Capability::ClipboardImage, move || match mandara_services::clipboard::paste::image(MAX_PRIVATE_PICTURE_BYTES as usize)? {
        Some(bytes) => kept(&pictures::read(&bytes)?.into_rgba8(), codes),
        None => Ok(Made::Reply(json!({ "picture": null }))),
    }, cx)
}

/// The copied text, as much of it as a plugin may have.
fn copied_text(plugin: &str, r: &Request, cx: &mut App) -> Result<(), String> {
    work(plugin, r.id, Capability::ClipboardRead, || Ok(Made::Reply(json!({ "text": mandara_services::clipboard::paste::text(super::MAX_CLIPBOARD_TEXT)? }))), cx)
}

fn copy(plugin: &str, r: &Request, cx: &mut App) -> Result<(), String> {
    let entry = open_picture(plugin, &r.payload)?;
    work(plugin, r.id, Capability::ClipboardWrite, move || {
        let bytes = pictures::png(&pictures::open(&entry.path)?.into_rgba8())?;
        mandara_services::clipboard::serve(bytes, Some("image/png".into()))?;
        Ok(Made::Reply(json!({ "copied": true })))
    }, cx)
}

// ── Pictures ─────────────────────────────────────────────────────────────

/// The picture `picture` names, if the plugin may have what is in it.
fn open_picture(plugin: &str, payload: &Map<String, Value>) -> Result<mandara_plugins::wasm::ImageEntry, String> {
    let entry = entry(plugin, payload, "picture")?;
    if entry.origin.is_open_to_plugin() { Ok(entry) } else { Err("this works with pictures the person gave the plugin and its own".into()) }
}

fn picture_work(plugin: &str, r: &Request, cx: &mut App) -> Result<(), String> {
    let p = &r.payload;
    let number = |key: &str, default: u64| p.get(key).map_or(Some(default), Value::as_u64).and_then(|n| u32::try_from(n).ok()).ok_or_else(|| format!("`{key}` is out of range"));
    let gray = match text(p, "format").as_str() {
        "gray" => true,
        "" | "rgba" => false,
        _ => return Err("`format` is \"gray\" or \"rgba\"".into()),
    };
    let job: Work = match r.operation.as_str() {
        "codes" => {
            let entry = open_picture(plugin, p)?;
            Box::new(move || Ok(Made::Reply(json!({ "codes": found(&pictures::codes(&pictures::open(&entry.path)?.into_luma8())) }))))
        }
        "pixels" => {
            let (entry, side) = (open_picture(plugin, p)?, number("max", PIXELS_SIDE)?);
            Box::new(move || {
                let (width, height, bytes) = pictures::pixels(pictures::open(&entry.path)?, side, gray);
                let body = mandara_services::plugin_net::encode_bytes(&bytes);
                Ok(Made::Reply(json!({ "width": width, "height": height, "format": if gray { "gray" } else { "rgba" }, "base64": body })))
            })
        }
        "make" => {
            let (width, height, scale) = (number("width", 0)?, number("height", 0)?, number("scale", 1)?);
            let bytes = mandara_services::plugin_net::decode_bytes(&text(p, "base64"))?;
            let format = if gray { pictures::Pixels::Gray } else { pictures::Pixels::Rgba };
            Box::new(move || kept(&pictures::make(width, height, format, &bytes, scale)?, false))
        }
        _ => return Err("unknown operation".into()),
    };
    work(plugin, r.id, Capability::Pictures, job, cx)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn object(value: Value) -> Map<String, Value> {
        value.as_object().unwrap().clone()
    }

    #[test]
    fn file_types_are_names_and_never_patterns_of_their_own() {
        let of = |types: Value| filter(&object(json!({ "types": types })));
        assert_eq!(filter(&Map::new()).unwrap(), None);
        assert_eq!(of(json!(["image/png", "image/*"])).unwrap().unwrap().1, ["image/png", "image/*"]);
        assert_eq!(of(json!([".csv", "text/plain"])).unwrap().unwrap(), (".csv, text/plain".into(), vec!["*.csv".into(), "text/plain".into()]));
        for bad in [json!([]), json!(["*"]), json!(["*/*"]), json!([".*"]), json!(["."]), json!(["image/"]), json!(["../x"]), json!([".a/b"]), json!("image/png"), json!(vec![".a"; MAX_TYPES + 1])] {
            assert!(of(bad.clone()).is_err(), "{bad}");
        }
    }

    #[test]
    fn a_saved_files_name_is_not_a_place() {
        assert_eq!(file_name(" codes.txt ").unwrap(), "codes.txt");
        assert_eq!(file_name("رموز.txt").unwrap(), "رموز.txt");
        for bad in ["", "..", ".bashrc", "a/b", "/etc/passwd", "\n", &"x".repeat(MAX_FILE_NAME + 1)] {
            assert!(file_name(bad).is_err(), "{bad:?}");
        }
    }

    #[test]
    fn a_chosen_file_says_its_name_and_never_its_place() {
        let dir = tempfile::tempdir().unwrap();
        let (real, link) = (dir.path().join("real.png"), dir.path().join("link.png"));
        std::fs::write(&real, b"12345").unwrap();
        std::os::unix::fs::symlink(&real, &link).unwrap();
        let mut issued = Vec::new();
        let about = hand_file(chosen(&link).unwrap(), |path, origin| {
            issued.push((path, origin));
            Some(issued.len() as u64)
        })
        .unwrap();
        assert_eq!(about, json!({ "name": "link.png", "size": 5, "picture": 1, "file": 2 }));
        let real = real.canonicalize().unwrap();
        assert_eq!(issued, [(real.clone(), ImageOrigin::PickedPicture), (real, ImageOrigin::PickedFile)]);
        assert!(chosen(dir.path()).is_none() && chosen(Path::new("/dev/null")).is_none(), "regular files only");
    }

    #[test]
    fn text_comes_in_whole_characters() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("text");
        std::fs::write(&path, "abcم").unwrap();
        let first = read_part(&path, 0, 4, true).unwrap();
        assert_eq!((first["body"].as_str(), first["next_offset"].as_u64(), first["eof"].as_bool()), (Some("abc"), Some(3), Some(false)));
        let rest = read_part(&path, 3, 4, true).unwrap();
        assert_eq!((rest["body"].as_str(), rest["eof"].as_bool()), (Some("م"), Some(true)));
        std::fs::write(&path, [0xff, 0xfe, 0, 1, 2]).unwrap();
        assert!(read_part(&path, 0, 4, true).is_err());
        assert_eq!(read_part(&path, 0, 4, false).unwrap()["body"], "//4AAQ==");
    }
}
