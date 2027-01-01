//! The plugin side of the broker: requests a plugin queued, replies waiting
//! for it, open subscriptions and the image handles it holds. Everything
//! is bounded ([`crate::extension`]'s limits) and owned by the plugin's
//! store, so it goes when the instance does.
//!
//! The host's brokers (in the shell) take the queued requests after each
//! call, act on them on their own threads or the UI's, and deliver the
//! results here; the next `extension-event` hands them to the plugin. A
//! plugin never waits: `submit` returns an id at once.

use std::collections::VecDeque;
use std::path::{Path, PathBuf};
use std::sync::Arc;

use crate::extension::{self, Access, Capability};
use crate::shell_control;

/// A request a plugin queued.
#[derive(Clone, Debug, PartialEq)]
pub struct Request {
    pub id: u64,
    pub capability: Capability,
    pub operation: String,
    /// The JSON object it sent.
    pub payload: serde_json::Map<String, serde_json::Value>,
}

impl Request {
    pub fn subscription(&self) -> bool {
        self.capability.is_subscription(&self.operation)
    }

    /// Whether it used up the click or key press it was made in.
    pub fn uses_gesture(&self) -> bool {
        match self.capability {
            Capability::ShellRead(_) | Capability::ShellControl(_) => shell_control::words(&self.payload).ok().and_then(|w| shell_control::rule(&w)).is_some_and(|r| r.level.needs_click()),
            _ => self.capability.needs_activation(&self.operation),
        }
    }

    /// The thing a shell command sets, when a newer value makes this
    /// request pointless ([`shell_control::setter`]).
    fn setter(&self) -> Option<Vec<String>> {
        if self.operation != "run" || !matches!(self.capability, Capability::ShellControl(_)) {
            return None;
        }
        shell_control::words(&self.payload).ok().and_then(|w| shell_control::setter(&w).map(<[String]>::to_vec))
    }
}

/// Where an image handle points, and why the plugin may see it (checked
/// again against the live grants before drawing).
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum ImageOrigin {
    /// A file in the plugin's own `assets/` folder.
    Asset,
    /// A wallpaper (`wallpaper.read`).
    Wallpaper,
    /// A file in a folder the person granted (`files.folders`).
    Folder(PathBuf),
    /// A project folder inside a folder the person granted (`files.folders`
    /// `projects`): a handle for `wallpaper.live`, never drawn.
    Project(PathBuf),
    /// A directory or regular file in a granted scope; never drawn as an image.
    Directory(PathBuf),
    File(PathBuf),
    /// A downloaded image from exactly the HTTPS host the person granted.
    Network(String),
    /// A downloaded image from any public HTTPS host (`net.images`).
    PublicWeb,
    /// The playing track's cover (`media.read`).
    MediaArt,
    /// A file, and the same one as a picture, that the person chose for the
    /// plugin in a file dialog (`files.pick`).
    PickedFile,
    PickedPicture,
    /// A picture made for the plugin with this capability, which goes with
    /// its last handle.
    Private(Capability, Arc<PrivatePicture>),
}

/// A picture made for one plugin alone: a part of the screen, a camera's, a
/// copied one or its own. Its file is in the session's memory
/// (`$XDG_RUNTIME_DIR`), is readable by the person only, and is deleted when
/// nothing holds it any more: the handle was released, the plugin unloaded.
#[derive(Debug)]
pub struct PrivatePicture {
    path: PathBuf,
    bytes: u64,
}

impl PrivatePicture {
    /// Takes over `path`, a file of `bytes` bytes.
    pub fn new(path: PathBuf, bytes: u64) -> Arc<Self> {
        Arc::new(Self { path, bytes })
    }

    pub fn path(&self) -> &Path {
        &self.path
    }
}

impl PartialEq for PrivatePicture {
    fn eq(&self, other: &Self) -> bool {
        self.path == other.path
    }
}
impl Eq for PrivatePicture {}

impl Drop for PrivatePicture {
    fn drop(&mut self) {
        if let Err(e) = std::fs::remove_file(&self.path) {
            tracing::warn!("a plugin's picture stays until you log out: {e}");
        }
    }
}

impl ImageOrigin {
    /// The capability the origin needs (none for the plugin's own assets).
    pub fn capability(&self) -> Option<Capability> {
        match self {
            Self::Asset => None,
            Self::Wallpaper => Some(Capability::WallpaperRead),
            Self::Folder(_) | Self::Project(_) => Some(Capability::Folders),
            Self::Directory(_) | Self::File(_) => Some(Capability::FilesRead),
            Self::Network(host) => Some(Capability::Net(host.clone())),
            Self::PublicWeb => Some(Capability::NetImages),
            Self::MediaArt => Some(Capability::MediaRead),
            Self::PickedFile | Self::PickedPicture => Some(Capability::FilesPick),
            Self::Private(made_with, _) => Some(made_with.clone()),
        }
    }

    /// Whether the handle is a picture (a project handle isn't drawn).
    pub fn is_picture(&self) -> bool {
        !matches!(self, Self::Project(_) | Self::Directory(_) | Self::File(_) | Self::PickedFile)
    }

    /// Whether a small copy of the picture may stay in the thumbnail cache on
    /// disk: not of what the person handed over, nor of their screen.
    pub fn is_cached(&self) -> bool {
        !matches!(self, Self::PickedPicture | Self::Private(..))
    }

    /// Whether the plugin may have what is in the picture (its pixels, the
    /// codes on it), not only show it: the person handed it over, or it is
    /// the plugin's own.
    pub fn is_open_to_plugin(&self) -> bool {
        matches!(self, Self::Asset | Self::PickedPicture | Self::Private(..))
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ImageEntry {
    pub path: PathBuf,
    pub origin: ImageOrigin,
}

/// Largest image a plugin may ship in `assets/`.
pub const MAX_ASSET_BYTES: u64 = 512 * 1024;

/// Image extensions a handle may point at.
const IMAGE_EXTENSIONS: &[&str] = &["png", "jpg", "jpeg", "webp"];

/// Whether `path` names an image file by extension.
pub fn is_image(path: &Path) -> bool {
    path.extension().and_then(|e| e.to_str()).is_some_and(|e| IMAGE_EXTENSIONS.iter().any(|x| e.eq_ignore_ascii_case(x)))
}

/// A request the host took and hasn't answered (a subscription stays open
/// until cancelled).
struct Open {
    id: u64,
    subscription: bool,
    capability: Capability,
    /// A second capability it relies on (an `events` topic's read one).
    also: Option<Capability>,
    /// What it sets ([`Request::setter`]).
    setter: Option<Vec<String>>,
}

impl Open {
    fn allowed(&self, access: &Access) -> bool {
        access.allows(&self.capability) && self.also.as_ref().is_none_or(|c| access.allows(c))
    }
}

/// The read capability an `events` request's topic needs, if any.
fn topic_capability(r: &Request) -> Option<Capability> {
    if r.capability == Capability::FilesRead {
        return Some(Capability::Folders);
    }
    if r.capability != Capability::Events {
        return None;
    }
    let topic = r.payload.get("topic").and_then(serde_json::Value::as_str)?;
    extension::EVENT_TOPICS.iter().find(|(t, _)| *t == topic).and_then(|(_, c)| c.clone())
}

/// A result waiting to be handed over.
struct Waiting {
    id: u64,
    result: Result<String, String>,
    capability: Capability,
    also: Option<Capability>,
    /// A host cancellation contains no data protected by the old grant.
    invalidated: bool,
}

#[derive(Default)]
pub struct Broker {
    /// Queued and not yet taken by the host.
    queued: Vec<Request>,
    /// Taken and not yet answered.
    outstanding: Vec<Open>,
    /// Subscriptions the plugin cancelled (the host stops their sources).
    cancelled: Vec<u64>,
    /// Results waiting for the next `extension-event`, with the
    /// capabilities they rely on (re-checked when grants change).
    inbox: VecDeque<Waiting>,
    images: VecDeque<(u64, ImageEntry)>,
}

/// The answer a large waiting result gives up for newer ones when the
/// plugin's replies outgrow [`extension::MAX_INBOX_BYTES`].
pub const DROPPED_REPLY: &str = "reply dropped: too many large replies waiting";

/// The answer of a value a newer one took the place of.
pub const REPLACED_REPLY: &str = "{\"replaced\":true}";

/// Bytes a waiting result holds.
fn result_bytes(result: &Result<String, String>) -> usize {
    match result {
        Ok(body) | Err(body) => body.len(),
    }
}

/// The next id from `counter`, or `None` when it is spent: the counter
/// stops at its last value instead of wrapping (a wrapped id could match a
/// request still waiting).
fn next_id(counter: &std::sync::atomic::AtomicU64) -> Option<u64> {
    use std::sync::atomic::Ordering::Relaxed;
    let mut current = counter.load(Relaxed);
    loop {
        let next = current.checked_add(1)?;
        match counter.compare_exchange_weak(current, next, Relaxed, Relaxed) {
            Ok(id) => return Some(id),
            Err(seen) => current = seen,
        }
    }
}

impl Broker {
    /// A new permission generation invalidates work even when the same grants were restored.
    pub fn invalidate(&mut self) {
        for reply in &mut self.inbox {
            reply.result = Err(mandara_i18n::t("Plugin permissions changed. Try again.").to_string());
            reply.invalidated = true;
        }
        self.cancelled.extend(self.outstanding.iter().map(|request| request.id));
        for request in std::mem::take(&mut self.outstanding) {
            self.invalidated(request.id, request.capability);
        }
        for request in std::mem::take(&mut self.queued) {
            self.invalidated(request.id, request.capability);
        }
        self.release_images(|entry| matches!(entry.origin, ImageOrigin::Asset));
    }

    fn invalidated(&mut self, id: u64, capability: Capability) {
        if self.inbox.iter().any(|reply| reply.id == id) { return; }
        self.push_inbox(Waiting { id, result: Err(mandara_i18n::t("Plugin permissions changed. Try again.").to_string()), capability, also: None, invalidated: true });
    }

    /// Queues a result for the plugin: past [`extension::MAX_INBOX`]
    /// results the oldest goes; past [`extension::MAX_INBOX_BYTES`] bytes
    /// the oldest large ones are answered with [`DROPPED_REPLY`] instead.
    fn push_inbox(&mut self, waiting: Waiting) {
        if self.inbox.len() >= extension::MAX_INBOX {
            self.inbox.pop_front();
        }
        let id = waiting.id;
        self.inbox.push_back(waiting);
        self.trim_inbox(id);
    }

    /// Replaces the oldest large results (never `keep`'s) with
    /// [`DROPPED_REPLY`] until their bytes fit: every request is still
    /// answered, the plugin just learns it should ask again.
    /// Results this small aren't counted (at most [`extension::MAX_INBOX`]
    /// of them wait).
    fn trim_inbox(&mut self, keep: u64) {
        let large = |w: &Waiting| result_bytes(&w.result) > DROPPED_REPLY.len();
        let mut total: usize = self.inbox.iter().filter(|w| large(w)).map(|w| result_bytes(&w.result)).sum();
        while total > extension::MAX_INBOX_BYTES {
            let Some(waiting) = self.inbox.iter_mut().find(|w| w.id != keep && large(w)) else { break };
            total -= result_bytes(&waiting.result);
            waiting.result = Err(DROPPED_REPLY.into());
        }
    }
    /// A fresh id from one counter for the whole process (requests and
    /// image handles alike): a reloaded plugin never reuses an id, so a late
    /// result for its old instance can't answer a new request. `None` once
    /// the counter is spent (it never wraps round to reuse one).
    fn issue(&mut self) -> Option<u64> {
        static NEXT: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(1);
        next_id(&NEXT)
    }

    fn open(&self, subscription: bool) -> usize {
        self.outstanding.iter().filter(|o| o.subscription == subscription).count() + self.queued.iter().filter(|r| r.subscription() == subscription).count()
    }

    /// `broker.submit`: checks the capability against `access`, the
    /// payload's size and shape and the queue limits, then queues it.
    pub fn submit(&mut self, access: &Access, activated: bool, capability: &str, operation: String, payload: &str) -> Result<u64, String> {
        let capability = Capability::parse(capability)?;
        if let Some(why) = access.refuse_now(&capability, &operation, activated) {
            return Err(why);
        }
        let most = capability.max_payload(&operation);
        if payload.len() > most {
            return Err(format!("the payload is {} bytes (at most {most})", payload.len()));
        }
        let payload = match payload.trim() {
            "" => serde_json::Map::new(),
            text => match serde_json::from_str::<serde_json::Value>(text) {
                Ok(serde_json::Value::Object(map)) => map,
                Ok(_) => return Err("the payload must be a JSON object".into()),
                Err(e) => return Err(format!("the payload isn't JSON: {e}")),
            },
        };
        match &capability {
            // The scope and the setting are checked here first, and again by
            // the shell against the live config before anything is read or
            // written.
            Capability::Settings(scope) => {
                crate::settings_scope::Request::parse(scope, &operation, &payload)?;
            }
            // Which command it is, whether this area has it and whether it
            // needs a click: checked again by the shell, which knows the
            // command by its path.
            Capability::ShellRead(area) | Capability::ShellControl(area) => {
                let words = shell_control::words(&payload)?;
                shell_control::check(shell_control::rule(&words), &words, *area, matches!(capability, Capability::ShellControl(_)), activated)?;
                if operation == "subscribe" && !shell_control::WATCHED.contains(&words.join(" ").as_str()) {
                    return Err(format!("`{}` can't be followed (these can: {})", words.join(" "), shell_control::WATCHED.join(", ")));
                }
            }
            Capability::NetImages if !payload.get("url").is_some_and(serde_json::Value::is_string) => return Err("`url` (an https:// address) is needed".into()),
            _ => {}
        }
        if capability == Capability::Events {
            let topic = payload.get("topic").and_then(serde_json::Value::as_str).unwrap_or_default();
            let Some((_, needs)) = extension::EVENT_TOPICS.iter().find(|(t, _)| *t == topic) else {
                return Err(format!("unknown events topic `{topic}`"));
            };
            if let Some(needs) = needs.as_ref().filter(|c| !access.allows(c)) {
                return Err(format!("the `{topic}` topic also needs `{needs}`"));
            }
        }
        let request = Request { id: 0, capability, operation, payload };
        // A slider being dragged: the newest value stands for the ones
        // still waiting, so it always has a place.
        if let Some(target) = request.setter() {
            self.supersede(&target);
        }
        let subscription = request.subscription();
        let (open, limit) = if subscription { (self.open(true), extension::MAX_SUBSCRIPTIONS) } else { (self.open(false), extension::MAX_PENDING_REQUESTS) };
        if open >= limit {
            return Err(format!("too many {} at once (at most {limit})", if subscription { "subscriptions" } else { "waiting requests" }));
        }
        let id = self.issue().ok_or("no request ids are left")?;
        self.queued.push(Request { id, ..request });
        Ok(id)
    }

    /// Whether the newest queued request used up its click or key press.
    pub fn newest_used_gesture(&self) -> bool {
        self.queued.last().is_some_and(Request::uses_gesture)
    }

    /// Answers the waiting requests that set `target`: a newer value came.
    fn supersede(&mut self, target: &[String]) {
        let mut old: Vec<(u64, Capability)> = Vec::new();
        self.queued.retain(|r| {
            let same = r.setter().is_some_and(|t| t == target);
            if same {
                old.push((r.id, r.capability.clone()));
            }
            !same
        });
        self.outstanding.retain(|o| {
            let same = o.setter.as_deref() == Some(target);
            if same {
                old.push((o.id, o.capability.clone()));
            }
            !same
        });
        for (id, capability) in old {
            self.push_inbox(Waiting { id, result: Ok(REPLACED_REPLY.into()), capability, also: None, invalidated: false });
        }
    }

    /// `broker.cancel`.
    pub fn cancel(&mut self, id: u64) {
        self.queued.retain(|r| r.id != id);
        if let Some(at) = self.outstanding.iter().position(|o| o.id == id) {
            self.cancelled.push(self.outstanding.remove(at).id);
        }
        self.inbox.retain(|w| w.id != id);
    }

    /// Requests queued since the last take; they are outstanding until
    /// answered (subscriptions until cancelled).
    pub fn take_requests(&mut self) -> Vec<Request> {
        let taken = std::mem::take(&mut self.queued);
        self.outstanding.extend(taken.iter().map(|r| Open { id: r.id, subscription: r.subscription(), capability: r.capability.clone(), also: topic_capability(r), setter: r.setter() }));
        taken
    }

    /// Dispatched requests and subscriptions cancelled since the last take.
    pub fn take_cancelled(&mut self) -> Vec<u64> {
        std::mem::take(&mut self.cancelled)
    }

    /// Whether `id` still waits for an answer (or is an open subscription).
    pub fn is_open(&self, id: u64) -> bool {
        self.outstanding.iter().any(|o| o.id == id)
    }

    /// Stores a result for the plugin. A request's answer closes it; a
    /// subscription's update replaces an undelivered older one. Results for
    /// cancelled or unknown ids are dropped; an oversized one becomes an
    /// error; past [`extension::MAX_INBOX`] the oldest result goes.
    pub fn deliver(&mut self, access: &Access, id: u64, result: Result<String, String>) -> bool {
        let Some(at) = self.outstanding.iter().position(|o| o.id == id) else { return false };
        // Re-checked on every delivery: a revoked grant stops the data at
        // once, even before the revocation reached `close_where`.
        if !self.outstanding[at].allowed(access) {
            let open = self.outstanding.remove(at);
            if open.subscription {
                self.cancelled.push(open.id);
            }
            return false;
        }
        let subscription = self.outstanding[at].subscription;
        let (capability, also) = (self.outstanding[at].capability.clone(), self.outstanding[at].also.clone());
        if !subscription {
            self.outstanding.remove(at);
        }
        // Errors are bounded like answers (another plugin can write them).
        let result = match result {
            Ok(body) if body.len() > extension::MAX_REPLY_BYTES => Err(format!("the reply was larger than {} bytes", extension::MAX_REPLY_BYTES)),
            Err(why) if why.len() > extension::MAX_REPLY_BYTES => Err(format!("the error was larger than {} bytes", extension::MAX_REPLY_BYTES)),
            other => other,
        };
        if subscription && let Some(slot) = self.inbox.iter_mut().find(|w| w.id == id) {
            slot.result = result;
            self.trim_inbox(id);
            return true;
        }
        self.push_inbox(Waiting { id, result, capability, also, invalidated: false });
        true
    }

    /// Closes the open requests and subscriptions whose capability `close`
    /// picks (a revoked grant), and the queued ones: later results for them
    /// are dropped, and closed subscriptions are reported as cancelled.
    pub fn close_where(&mut self, access: &Access) {
        // Results already waiting are dropped too: nothing read under a
        // revoked grant is handed over afterwards.
        self.inbox.retain(|w| w.invalidated || (access.allows(&w.capability) && w.also.as_ref().is_none_or(|c| access.allows(c))));
        self.queued.retain(|r| access.allows(&r.capability) && topic_capability(r).is_none_or(|c| access.allows(&c)));
        let cancelled = &mut self.cancelled;
        self.outstanding.retain(|o| {
            let shut = !o.allowed(access);
            if shut {
                cancelled.push(o.id);
            }
            !shut
        });
    }

    /// A changed folder scope invalidates listings, reads and their waiting replies.
    pub fn close_folders(&mut self) {
        let scoped = |capability: &Capability| matches!(capability, Capability::Folders | Capability::FilesRead);
        self.inbox.retain(|reply| reply.invalidated || !scoped(&reply.capability));
        self.queued.retain(|request| !scoped(&request.capability));
        let cancelled = &mut self.cancelled;
        self.outstanding.retain(|request| {
            if !scoped(&request.capability) { return true; }
            cancelled.push(request.id);
            false
        });
    }

    /// Requests or cancellations the host hasn't taken yet.
    pub fn has_queued(&self) -> bool {
        !self.queued.is_empty() || !self.cancelled.is_empty()
    }

    pub fn has_replies(&self) -> bool {
        !self.inbox.is_empty()
    }

    pub fn take_replies(&mut self) -> Vec<(u64, Result<String, String>)> {
        self.inbox.drain(..).map(|w| (w.id, w.result)).collect()
    }

    /// A handle for `entry` (the same one if it already has one). Past
    /// [`extension::MAX_IMAGE_HANDLES`] the oldest handle is released.
    /// `None` once ids are spent.
    pub fn issue_image(&mut self, entry: ImageEntry) -> Option<u64> {
        if let Some((id, _)) = self.images.iter().find(|(_, e)| *e == entry) {
            return Some(*id);
        }
        let id = self.issue()?;
        if self.images.len() >= extension::MAX_IMAGE_HANDLES {
            self.images.pop_front();
        }
        self.images.push_back((id, entry));
        self.trim_private();
        Some(id)
    }

    /// Lets go of the oldest private pictures past their number and bytes
    /// (never of the newest: it was just asked for).
    fn trim_private(&mut self) {
        let size = |entry: &ImageEntry| match &entry.origin {
            ImageOrigin::Private(_, picture) => Some(picture.bytes),
            _ => None,
        };
        loop {
            let (count, bytes) = self.images.iter().filter_map(|(_, e)| size(e)).fold((0, 0), |(n, sum), b| (n + 1, sum + b));
            if count <= 1 || (count <= extension::MAX_PRIVATE_PICTURES && bytes <= extension::MAX_PRIVATE_PICTURE_BYTES) {
                return;
            }
            let Some(oldest) = self.images.iter().position(|(_, e)| size(e).is_some()) else { return };
            self.images.remove(oldest);
        }
    }

    pub fn image(&self, handle: u64) -> Option<&ImageEntry> {
        self.images.iter().find(|(id, _)| *id == handle).map(|(_, e)| e)
    }

    /// Releases handles whose origin is no longer allowed (a revoked grant).
    pub fn release_images(&mut self, mut keep: impl FnMut(&ImageEntry) -> bool) {
        self.images.retain(|(_, e)| keep(e));
        if self.images.capacity() > extension::MAX_IMAGE_HANDLES && self.images.len() < extension::MAX_IMAGE_HANDLES / 2 {
            self.images.shrink_to_fit();
        }
    }

    pub fn image_count(&self) -> usize {
        self.images.len()
    }
}

/// `broker.asset-image`: an image in `<plugin dir>/assets/`. The name is a
/// plain file name (no folders) with an image extension, and the file must
/// really be inside `assets/` (a symlink pointing out is refused).
pub fn asset_path(plugin_dir: &Path, name: &str) -> Result<PathBuf, String> {
    let plain = !name.is_empty() && name.len() <= extension::MAX_NAME_LEN && !name.starts_with('.') && name.chars().all(|c| c.is_ascii_alphanumeric() || "-_.".contains(c));
    if !plain || !is_image(Path::new(name)) {
        return Err(format!("`{name}` isn't a PNG, JPEG or WebP file name in assets/"));
    }
    let assets = plugin_dir.join("assets");
    let path = assets.join(name);
    let (Ok(real), Ok(root)) = (path.canonicalize(), assets.canonicalize()) else { return Err(format!("assets/{name} doesn't exist")) };
    if !real.starts_with(&root) || !real.is_file() {
        return Err(format!("assets/{name} isn't a file inside assets/"));
    }
    // Decoded once per drawn size; a small file keeps that cheap.
    if std::fs::metadata(&real).map(|m| m.len()).unwrap_or(u64::MAX) > MAX_ASSET_BYTES {
        return Err(format!("assets/{name} is larger than {} KiB", MAX_ASSET_BYTES / 1024));
    }
    Ok(real)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn access() -> Access {
        Access::new(&["media.read".into(), "media.control".into(), "net:api.example.com".into()], &["media.read".into(), "media.control".into(), "net:api.example.com".into()])
    }

    #[test]
    fn scope_changes_cancel_file_jobs_and_drop_their_already_waiting_bytes() {
        let capabilities = ["files.folders".into(), "files.read".into(), "media.read".into()];
        let mut access = Access::new(&capabilities, &capabilities);
        access.folders.push("/approved".into());
        let mut broker = Broker::default();
        let bytes = broker.submit(&access, false, "files.read", "read".into(), "{\"file\":1}").unwrap();
        let listing = broker.submit(&access, false, "files.read", "entries".into(), "{\"folder\":0}").unwrap();
        let media = broker.submit(&access, false, "media.read", "status".into(), "{}").unwrap();
        broker.take_requests();
        broker.deliver(&access, bytes, Ok("private bytes".into()));
        broker.submit(&access, false, "files.read", "read".into(), "{\"file\":2}").unwrap();
        broker.close_folders();
        assert!(!broker.has_replies());
        assert!(!broker.is_open(listing));
        assert!(broker.is_open(media));
        assert_eq!(broker.take_cancelled(), [listing]);
        assert!(broker.take_requests().is_empty());
        assert!(!broker.deliver(&access, listing, Ok("late bytes after regrant".into())));
    }

    /// A file that is a plugin's private picture, and its entry.
    fn private(dir: &Path, name: &str, bytes: u64) -> (PathBuf, ImageEntry) {
        let path = dir.join(name);
        std::fs::write(&path, b"picture").unwrap();
        (path.clone(), ImageEntry { path: path.clone(), origin: ImageOrigin::Private(Capability::ScreenCapture, PrivatePicture::new(path, bytes)) })
    }

    #[test]
    fn a_private_picture_is_deleted_with_its_last_handle() {
        let dir = tempfile::tempdir().unwrap();
        let mut b = Broker::default();
        let (first, entry) = private(dir.path(), "first", 10);
        let handle = b.issue_image(entry).unwrap();
        // Someone still drawing it keeps it, and only as long as they do.
        let drawing = b.image(handle).cloned();
        b.release_images(|_| false);
        assert!(b.image(handle).is_none() && first.exists());
        drop(drawing);
        assert!(!first.exists());
        let (second, entry) = private(dir.path(), "second", 10);
        b.issue_image(entry).unwrap();
        drop(b);
        assert!(!second.exists(), "an unloaded plugin leaves none");
    }

    #[test]
    fn private_pictures_are_few_and_the_newest_always_stays() {
        let dir = tempfile::tempdir().unwrap();
        let mut b = Broker::default();
        let asset = b.issue_image(ImageEntry { path: "asset.png".into(), origin: ImageOrigin::Asset }).unwrap();
        let made: Vec<_> = (0..=extension::MAX_PRIVATE_PICTURES).map(|i| private(dir.path(), &i.to_string(), 10)).collect();
        let (paths, entries): (Vec<_>, Vec<_>) = made.into_iter().unzip();
        entries.into_iter().for_each(|e| assert!(b.issue_image(e).is_some()));
        assert_eq!(paths.iter().filter(|p| p.exists()).count(), extension::MAX_PRIVATE_PICTURES);
        assert!(!paths[0].exists() && b.image(asset).is_some(), "the oldest private one goes");
        let (big, entry) = private(dir.path(), "big", extension::MAX_PRIVATE_PICTURE_BYTES + 1);
        let handle = b.issue_image(entry).unwrap();
        assert!(big.exists() && b.image(handle).is_some() && !paths.iter().any(|p| p.exists()));
    }

    #[test]
    fn only_what_carries_a_file_may_be_large_and_dialogs_need_a_click() {
        let all: Vec<String> = ["files.pick", "pictures", "screen.capture", "camera.use", "clipboard.image"].map(String::from).into();
        let access = Access::new(&all, &all);
        let large = serde_json::json!({ "text": "x".repeat(200 * 1024) }).to_string();
        let mut b = Broker::default();
        assert!(b.submit(&access, true, "files.pick", "save".into(), &large).is_ok());
        assert!(b.submit(&access, false, "pictures", "make".into(), &large).is_ok());
        assert!(b.submit(&access, true, "files.pick", "open".into(), &large).unwrap_err().contains("bytes"));
        assert!(b.submit(&access, false, "pictures", "codes".into(), &large).is_err());
        for (capability, operation) in [("files.pick", "open"), ("files.pick", "save"), ("screen.capture", "region"), ("camera.use", "start"), ("clipboard.image", "picture")] {
            assert!(b.submit(&access, false, capability, operation.into(), "{}").unwrap_err().contains("click"), "{capability} {operation}");
        }
        assert!(b.submit(&access, false, "camera.use", "stop".into(), "{}").is_ok());
        let ungranted = Access::new(&all, &[]);
        assert!(ungranted.allows(&Capability::Pictures) && !ungranted.allows(&Capability::ScreenCapture) && !ungranted.allows(&Capability::Camera));
    }

    fn command(words: &[&str]) -> String {
        serde_json::json!({ "command": words }).to_string()
    }

    fn shell_access() -> Access {
        let all: Vec<String> = ["shell.control:audio", "shell.read:network", "shell.control:session"].map(String::from).into();
        Access::new(&all, &all)
    }

    #[test]
    fn shell_commands_are_checked_when_they_are_asked_for() {
        let access = shell_access();
        let mut b = Broker::default();
        let mut run = |cap: &str, words: &[&str], click: bool| b.submit(&access, click, cap, "run".into(), &command(words));
        assert!(run("shell.control:audio", &["audio", "volume", "set", "40"], false).is_ok());
        assert!(run("shell.read:network", &["network", "status"], false).is_ok());
        for (cap, words, click, why) in [
            ("shell.read:network", &["network", "wifi", "power", "off"][..], true, "shell.control:network"),
            ("shell.control:audio", &["network", "status"], true, "shell.read:network"),
            ("shell.control:session", &["session", "do", "shutdown"], false, "click"),
            ("shell.control:session", &["config", "set", "/plugins", "{}"], true, "never"),
            ("shell.control:session", &["no-such-thing"], true, "isn't a command"),
            ("shell.control:network", &["network", "status"], true, "permissions"),
        ] {
            let e = run(cap, words, click).unwrap_err();
            assert!(e.contains(why), "{e}");
        }
        assert!(b.submit(&access, true, "shell.control:audio", "run".into(), "{\"command\":\"audio mute\"}").is_err());
    }

    #[test]
    fn a_risky_command_uses_up_the_click() {
        let access = shell_access();
        let mut b = Broker::default();
        b.submit(&access, true, "shell.control:audio", "run".into(), &command(&["audio", "mute"])).unwrap();
        assert!(!b.newest_used_gesture());
        b.submit(&access, true, "shell.control:session", "run".into(), &command(&["session", "do", "reboot"])).unwrap();
        assert!(b.newest_used_gesture());
    }

    #[test]
    fn only_kept_states_can_be_followed() {
        let access = shell_access();
        let mut b = Broker::default();
        let id = b.submit(&access, false, "shell.control:audio", "subscribe".into(), &command(&["audio", "status"])).unwrap();
        assert!(b.take_requests()[0].subscription());
        assert!(b.deliver(&access, id, Ok("1".into())) && b.is_open(id));
        assert!(b.submit(&access, false, "shell.control:audio", "subscribe".into(), &command(&["audio", "volume", "up"])).is_err());
        assert!(b.submit(&access, false, "shell.read:network", "subscribe".into(), &command(&["network", "wifi", "list"])).is_err());
    }

    /// A drag asks far more often than answers come back: the newest value
    /// always gets through, and every older one is answered.
    #[test]
    fn a_dragged_slider_never_runs_out_of_requests() {
        let access = shell_access();
        let mut b = Broker::default();
        let mut ids = Vec::new();
        for v in 0..extension::MAX_PENDING_REQUESTS * 3 {
            ids.push(b.submit(&access, false, "shell.control:audio", "run".into(), &command(&["audio", "volume", "set", &v.to_string()])).unwrap());
            if v % 2 == 0 {
                b.take_requests();
            }
        }
        let last = ids.pop().unwrap();
        assert_eq!(b.take_requests().iter().map(|r| r.id).collect::<Vec<_>>(), [last]);
        assert!(!b.deliver(&access, ids[0], Ok("late".into())), "an older one's result is dropped");
        let replies = b.take_replies();
        assert_eq!(replies.iter().map(|(id, _)| *id).collect::<Vec<_>>(), ids);
        assert!(replies.iter().all(|(_, r)| r.as_deref() == Ok(REPLACED_REPLY)));
        // Another stream's volume isn't the same thing.
        b.submit(&access, false, "shell.control:audio", "run".into(), &command(&["audio", "stream", "volume", "7", "40"])).unwrap();
        b.submit(&access, false, "shell.control:audio", "run".into(), &command(&["audio", "stream", "volume", "8", "40"])).unwrap();
        assert_eq!(b.take_requests().len(), 2);
    }

    #[test]
    fn cancelling_a_dispatched_one_shot_reports_its_id_to_the_host_queue() {
        let mut broker = Broker::default();
        let access = access();
        let id = broker.submit(&access, false, "net:api.example.com", "fetch-binary".into(), "{}").unwrap();
        broker.take_requests();
        broker.cancel(id);
        assert_eq!(broker.take_cancelled(), [id]);
        assert!(!broker.is_open(id));
        assert!(!broker.deliver(&access, id, Ok("late".into())));
    }

    #[test]
    fn submit_checks_grants_payloads_and_limits() {
        let mut b = Broker::default();
        let a = access();
        assert!(b.submit(&a, true, "wallpaper.set", "apply".into(), "{}").unwrap_err().contains("permissions"));
        assert!(b.submit(&Access::new(&["media.read".into()], &[]), true, "media.read", "status".into(), "").unwrap_err().contains("granted"));
        assert!(b.submit(&a, true, "media.read", "status".into(), "[1]").unwrap_err().contains("object"));
        assert!(b.submit(&a, true, "media.read", "status".into(), &"x".repeat(extension::MAX_PAYLOAD_BYTES + 1)).unwrap_err().contains("bytes"));
        for _ in 0..extension::MAX_PENDING_REQUESTS {
            b.submit(&a, true, "media.control", "next".into(), "{}").unwrap();
        }
        assert!(b.submit(&a, true, "media.control", "next".into(), "{}").unwrap_err().contains("too many"), "the queue is bounded");
        for _ in 0..extension::MAX_SUBSCRIPTIONS {
            b.submit(&a, true, "media.read", "subscribe".into(), "").unwrap();
        }
        assert!(b.submit(&a, true, "media.read", "subscribe".into(), "").is_err(), "subscriptions are bounded");
        // Taking requests doesn't free their slots: they're outstanding.
        let taken = b.take_requests();
        assert_eq!(taken.len(), extension::MAX_PENDING_REQUESTS + extension::MAX_SUBSCRIPTIONS);
        assert!(b.submit(&a, true, "media.control", "next".into(), "{}").is_err());
        assert!(b.deliver(&a, taken[0].id, Ok("{}".into())));
        assert!(b.submit(&a, true, "media.control", "next".into(), "{}").is_ok(), "an answer frees its slot");
    }

    #[test]
    fn replies_are_bounded_coalesced_and_dropped_after_cancel() {
        let mut b = Broker::default();
        let a = access();
        let sub = b.submit(&a, true, "media.read", "subscribe".into(), "").unwrap();
        let req = b.submit(&a, true, "media.read", "status".into(), "").unwrap();
        b.take_requests();
        assert!(b.deliver(&a, sub, Ok("1".into())) && b.deliver(&a, sub, Ok("2".into())));
        assert_eq!(b.take_replies(), vec![(sub, Ok("2".into()))], "an undelivered update is replaced");
        assert!(b.deliver(&a, req, Ok("x".repeat(extension::MAX_REPLY_BYTES + 1))));
        assert!(b.take_replies()[0].1.as_ref().unwrap_err().contains("larger"));
        assert!(!b.deliver(&a, req, Ok("again".into())), "an answered request is closed");
        b.cancel(sub);
        assert_eq!(b.take_cancelled(), [sub]);
        assert!(!b.deliver(&a, sub, Ok("late".into())), "no updates after cancel");
        assert!(!b.has_replies());
    }

    #[test]
    fn replies_waiting_when_a_grant_is_revoked_are_dropped() {
        let mut b = Broker::default();
        let a = access();
        let status = b.submit(&a, false, "media.read", "status".into(), "").unwrap();
        let next = b.submit(&a, false, "media.control", "next".into(), "").unwrap();
        b.take_requests();
        assert!(b.deliver(&a, status, Ok("{\"title\":\"private\"}".into())));
        assert!(b.deliver(&a, next, Ok("{}".into())));
        b.close_where(&Access::new(&["media.read".into(), "media.control".into()], &["media.control".into()]));
        assert_eq!(b.take_replies().iter().map(|(id, _)| *id).collect::<Vec<_>>(), [next], "the media.read answer never reaches the plugin");
    }

    #[test]
    fn replies_are_bounded_in_bytes_as_well_as_count() {
        let mut b = Broker::default();
        let a = Access::new(&["net:api.example.com".into()], &["net:api.example.com".into()]);
        let big = "x".repeat(extension::MAX_REPLY_BYTES);
        let ids: Vec<u64> = (0..3).map(|_| b.submit(&a, false, "net:api.example.com", "fetch-binary".into(), "{}").unwrap()).collect();
        b.take_requests();
        for id in &ids {
            assert!(b.deliver(&a, *id, Ok(big.clone())), "a reply at the limit is delivered whole, never cut");
        }
        let replies = b.take_replies();
        assert_eq!(replies.iter().map(|(id, _)| *id).collect::<Vec<_>>(), ids, "every request is answered");
        assert_eq!(replies[0].1, Err(DROPPED_REPLY.to_string()), "the oldest gave up its bytes to keep the inbox within them");
        assert!(replies[1..].iter().all(|(_, r)| r.as_ref().is_ok_and(|body| body.len() == extension::MAX_REPLY_BYTES)));
    }

    #[test]
    fn settings_requests_are_checked_against_their_scope_and_need_a_gesture_to_change() {
        let declared = ["settings:/style".to_string(), "settings:/bar/height".into(), "net.images".into()];
        let a = Access::new(&declared, &declared);
        let mut b = Broker::default();
        assert!(b.submit(&a, false, "settings:/style", "get".into(), r#"{"pointer":"/style/radius_scale"}"#).is_ok());
        assert!(b.submit(&a, false, "settings:/style", "set".into(), r#"{"pointer":"/style/radius_scale","value":1.2}"#).unwrap_err().contains("click"));
        assert!(b.submit(&a, true, "settings:/style", "set".into(), r#"{"pointer":"/style/radius_scale","value":1.2}"#).is_ok());
        assert!(b.submit(&a, true, "settings:/style", "set".into(), r#"{"pointer":"/theme/mode","value":"dark"}"#).unwrap_err().contains("outside"));
        assert!(b.submit(&a, true, "settings:/bar/height", "set".into(), r#"{"pointer":"/bar/middle_click/command","value":"x"}"#).is_err());
        assert!(b.submit(&a, true, "settings:/style", "set".into(), r#"{"pointer":"/style/card_style","value":"/etc/passwd"}"#).unwrap_err().contains("paths"));
        assert!(b.submit(&a, true, "settings:/style", "set".into(), r#"{"pointer":"/style/radius_scale"}"#).unwrap_err().contains("value"));
        assert!(b.submit(&a, true, "settings:/style", "set".into(), r#"{"changes":[{"pointer":"/style/radius_scale","value":1.2},{"pointer":"/style/shadows","value":false}]}"#).is_ok(), "one gesture, one batch");
        assert!(b.submit(&a, true, "settings:/style", "set".into(), r#"{"changes":[{"pointer":"/style/shadows","value":false},{"pointer":"/theme/mode","value":"dark"}]}"#).unwrap_err().contains("outside"));
        assert!(b.submit(&a, true, "settings:/plugins", "get".into(), r#"{"pointer":"/plugins/grants"}"#).is_err(), "no such capability can even be named");
        assert!(b.submit(&a, false, "net.images", "fetch-image".into(), "{}").unwrap_err().contains("url"));
        assert!(b.submit(&a, false, "net.images", "fetch-image".into(), r#"{"url":"https://cdn.example.org/a.png"}"#).is_ok());
    }

    #[test]
    fn ids_are_never_reused_across_instances() {
        let (mut one, mut two) = (Broker::default(), Broker::default());
        let a = access();
        let first = one.submit(&a, false, "media.read", "status".into(), "").unwrap();
        let second = two.submit(&a, false, "media.read", "status".into(), "").unwrap();
        assert_ne!(first, second);
    }

    #[test]
    fn revoking_a_topics_read_capability_closes_it() {
        let mut b = Broker::default();
        let both = Access::new(&["events".into(), "windows.read".into()], &["events".into(), "windows.read".into()]);
        let sub = b.submit(&both, false, "events", "subscribe".into(), "{\"topic\": \"windows\"}").unwrap();
        b.take_requests();
        let events_only = Access::new(&["events".into(), "windows.read".into()], &["events".into()]);
        assert!(!b.deliver(&events_only, sub, Ok("{}".into())), "no window titles once windows.read is revoked");
        assert_eq!(b.take_cancelled(), [sub]);
    }

    #[test]
    fn event_topics_need_their_read_capability() {
        let mut b = Broker::default();
        let a = Access::new(&["events".into(), "windows.read".into()], &["events".into()]);
        assert!(b.submit(&a, false, "events", "subscribe".into(), "{\"topic\": \"theme\"}").is_ok());
        assert!(b.submit(&a, false, "events", "subscribe".into(), "{\"topic\": \"windows\"}").unwrap_err().contains("windows.read"));
        assert!(b.submit(&a, false, "events", "subscribe".into(), "{\"topic\": \"keystrokes\"}").unwrap_err().contains("unknown"));
    }

    #[test]
    fn revoking_closes_what_relied_on_the_grant() {
        let mut b = Broker::default();
        let a = access();
        let sub = b.submit(&a, true, "media.read", "subscribe".into(), "").unwrap();
        let next = b.submit(&a, true, "media.control", "next".into(), "").unwrap();
        b.take_requests();
        let queued = b.submit(&a, true, "media.read", "status".into(), "").unwrap();
        b.close_where(&Access::new(&["media.read".into(), "media.control".into()], &["media.control".into()]));
        assert_eq!(b.take_cancelled(), [sub]);
        assert!(!b.is_open(sub) && b.is_open(next));
        assert!(b.take_replies().is_empty());
        assert!(b.take_requests().iter().all(|r| r.id != queued), "queued media.read requests are dropped");
    }

    /// A spent counter stops issuing instead of wrapping round to old ids.
    #[test]
    fn ids_are_never_reused_when_the_counter_is_spent() {
        let counter = std::sync::atomic::AtomicU64::new(u64::MAX - 1);
        assert_eq!(next_id(&counter), Some(u64::MAX - 1));
        assert_eq!(next_id(&counter), None);
        assert_eq!(next_id(&counter), None, "still spent, never wrapped");
    }

    #[test]
    fn image_handles_are_reused_and_bounded() {
        let mut b = Broker::default();
        let entry = |n: usize| ImageEntry { path: PathBuf::from(format!("/x/{n}.png")), origin: ImageOrigin::Asset };
        let first = b.issue_image(entry(0)).unwrap();
        assert_eq!(b.issue_image(entry(0)), Some(first));
        for n in 1..=extension::MAX_IMAGE_HANDLES {
            b.issue_image(entry(n)).unwrap();
        }
        assert_eq!(b.image_count(), extension::MAX_IMAGE_HANDLES);
        assert!(b.image(first).is_none(), "the oldest handle was released");
        b.release_images(|e| e.path != Path::new("/x/1.png"));
        assert_eq!(b.image_count(), extension::MAX_IMAGE_HANDLES - 1);
    }

    #[test]
    fn assets_stay_inside_the_folder() {
        let root = std::env::temp_dir().join(format!("mandara-assets-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        std::fs::create_dir_all(root.join("assets")).unwrap();
        std::fs::write(root.join("assets/moon.png"), b"png").unwrap();
        std::fs::write(root.join("secret.png"), b"png").unwrap();
        std::os::unix::fs::symlink(root.join("secret.png"), root.join("assets/link.png")).unwrap();
        assert!(asset_path(&root, "moon.png").is_ok());
        for bad in ["../secret.png", "link.png", "moon.svg", ".hidden.png", "a/b.png", "missing.png", ""] {
            assert!(asset_path(&root, bad).is_err(), "{bad}");
        }
        std::fs::remove_dir_all(root).unwrap();
    }
}
