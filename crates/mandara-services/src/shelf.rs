//! The desktop's shelf on the session bus: `org.mandara.Shelf1` at
//! `/org/mandara/Shelf1`, through which a file manager's own shelf and
//! Mandara's floating shelves (the Stash plugin) hold the same files. The
//! interface is written down in docs/plugins.md, "The shelf on the bus", so
//! that any desktop may serve it and any file manager follow it.
//!
//! Only the transport is here: calls are checked, bounded and handed to
//! whoever holds the shelves as [`Request`]s, one queue in the order they
//! came, and [`Server::changed`] is told once for many changes. It runs as a
//! task on the shared service runtime with a connection of its own; nothing
//! is polled. Dropping the [`Server`] ends the task and lets go of the name.

use std::collections::{HashMap, HashSet};
use std::path::{Component, Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use async_channel::{Receiver, Sender};
use futures::FutureExt as _;
use futures::future::{BoxFuture, Shared};
use zbus::fdo;
use zbus::object_server::SignalEmitter;

use crate::runtime::{self, Backoff};

/// The well-known name, and the interface's.
pub const NAME: &str = "org.mandara.Shelf1";
pub const PATH: &str = "/org/mandara/Shelf1";
/// Most files one `Add` may bring.
pub const MAX_ADDED: usize = 500;
/// Most files the shelves share, and most a `Remove` or a `Moved` names.
pub const MAX_SHARED: usize = 5_000;

/// Changes within this time are told as one.
const SETTLE: Duration = Duration::from_millis(50);
/// Calls handed on and not taken yet; more are refused.
const REQUESTS_QUEUED: usize = 16;
/// Waits before connecting again once the bus is gone.
const RECONNECT: Backoff = Backoff::new(Duration::from_secs(1), Duration::from_secs(60));

/// A file or folder on a shelf.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct SharedFile {
    pub id: u64,
    pub path: PathBuf,
    pub dir: bool,
}

/// An open shelf with its files; what else it holds (text, links, pictures
/// it keeps itself) isn't a file and isn't listed.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct SharedShelf {
    pub id: u64,
    pub minimized: bool,
    pub files: Vec<SharedFile>,
}

/// Why a request was refused.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Refused {
    /// No open shelf has that id.
    NoSuchShelf,
    /// The files are on a drive that doesn't answer. Nothing was done, and
    /// nothing will be.
    NoAnswer,
}

impl From<Refused> for fdo::Error {
    fn from(refused: Refused) -> Self {
        match refused {
            Refused::NoSuchShelf => Self::InvalidArgs("no open shelf has that id".into()),
            Refused::NoAnswer => Self::Failed("a drive doesn't answer: nothing was done".into()),
        }
    }
}

/// What a call that looked at files did: the revision then, and the shelf
/// the files are on (0: none, or not asked).
pub type Landed = Result<(u64, u64), Refused>;

/// A call, already checked, to answer once it is done: what `List` says
/// next includes it. They are to be done in the order they arrive, each
/// before the next is begun. One dropped unanswered fails for its caller.
#[derive(Debug)]
pub enum Request {
    List { reply: Sender<(u64, Vec<SharedShelf>)> },
    /// Files for `shelf` (0: the newest open one).
    Add { shelf: u64, paths: Vec<PathBuf>, reply: Sender<Landed> },
    Remove { items: HashSet<u64>, reply: Sender<u64> },
    /// Files that are elsewhere now, by where they were.
    Moved { files: HashMap<PathBuf, PathBuf>, reply: Sender<Landed> },
}

/// The running service; dropping it ends the task and frees the name.
pub struct Server {
    /// The newest revision, told by the task.
    revision: Arc<AtomicU64>,
    ping: Sender<()>,
}

impl Server {
    /// Serves on the session bus; the calls arrive on the receiver.
    pub fn start(revision: u64) -> (Self, Receiver<Request>) {
        Self::start_on(zbus::connection::Builder::session, revision)
    }

    fn start_on(bus: impl Fn() -> zbus::Result<zbus::connection::Builder<'static>> + Send + Sync + 'static, revision: u64) -> (Self, Receiver<Request>) {
        let (ping, pings) = async_channel::bounded(1);
        let (requests, calls) = async_channel::bounded(REQUESTS_QUEUED);
        let revision = Arc::new(AtomicU64::new(revision));
        let newest = revision.clone();
        runtime::spawn("shelf", async move {
            let mut backoff = RECONNECT;
            while !pings.is_closed() {
                match serve(&bus, &requests, &pings, &newest).await {
                    Ok(Ended::Dropped) => return,
                    Ok(Ended::BusGone) => {
                        tracing::info!("shelf: the session bus went away");
                        backoff.reset();
                    }
                    Err(e) => tracing::warn!("shelf: not on the bus: {e}"),
                }
                // A server dropped meanwhile isn't waited for.
                let mut wait = std::pin::pin!(runtime::sleep(backoff.next_delay()));
                loop {
                    futures::select! {
                        () = wait.as_mut().fuse() => break,
                        ping = pings.recv().fuse() => if ping.is_err() { return },
                    }
                }
            }
        });
        (Self { revision, ping }, calls)
    }

    /// The shelves are at `revision` now (coalesced; never blocks).
    pub fn changed(&self, revision: u64) {
        self.revision.store(revision, Ordering::Release);
        let _ = self.ping.try_send(());
    }
}

enum Ended {
    Dropped,
    BusGone,
}

async fn serve(bus: &impl Fn() -> zbus::Result<zbus::connection::Builder<'static>>, requests: &Sender<Request>, pings: &Receiver<()>, revision: &AtomicU64) -> zbus::Result<Ended> {
    let conn = runtime::connect(bus()?.serve_at(PATH, Shelf1::new(requests.clone()))?).await?;
    // Queued behind another owner, so a shell that takes over from one that
    // is ending has the name as soon as that lets go, and never replaces it.
    // (Two different flags have none in common: no flag. The default set
    // replaces the owner.)
    let queue = fdo::RequestNameFlags::ReplaceExisting & fdo::RequestNameFlags::DoNotQueue;
    if let fdo::RequestNameReply::InQueue = conn.request_name_with_flags(NAME, queue).await? {
        tracing::info!("shelf: another program serves {NAME}; queued until it ends");
    }
    let emitter = SignalEmitter::new(&conn, PATH)?;
    loop {
        futures::select! {
            () = conn.closed().fuse() => return Ok(Ended::BusGone),
            ping = pings.recv().fuse() => {
                if ping.is_err() {
                    break;
                }
                runtime::sleep(SETTLE).await;
                let _ = pings.try_recv();
                Shelf1::changed(&emitter, revision.load(Ordering::Acquire)).await?;
            }
        }
    }
    // Before the connection goes, so that nobody asks it any more.
    let _ = conn.release_name(NAME).await;
    Ok(Ended::Dropped)
}

/// A shelf as listed: its id, whether it is minimized, its files (id, URI,
/// whether a folder).
type Listed = (u64, bool, Vec<(u64, String, bool)>);

/// A call that looks at files.
#[derive(Clone, PartialEq, Eq)]
enum Looks {
    Add(u64, Vec<PathBuf>),
    Moved(HashMap<PathBuf, PathBuf>),
}

/// The answer to one, for everyone who asked the same (`None`: put away).
type Answer = Shared<BoxFuture<'static, Option<Landed>>>;

struct Shelf1 {
    requests: Sender<Request>,
    /// The last change handed on, while it is one that looks at files and
    /// isn't answered.
    last: Mutex<Option<(Looks, Answer)>>,
}

impl Shelf1 {
    fn new(requests: Sender<Request>) -> Self {
        Self { requests, last: Mutex::default() }
    }

    fn last(&self) -> std::sync::MutexGuard<'_, Option<(Looks, Answer)>> {
        self.last.lock().unwrap_or_else(|e| e.into_inner())
    }

    fn hand_on(&self, request: Request) -> fdo::Result<()> {
        self.requests.try_send(request).map_err(|e| if e.is_full() { fdo::Error::LimitsExceeded("too many calls are waiting".into()) } else { put_away() })
    }

    async fn ask<T>(&self, request: impl FnOnce(Sender<T>) -> Request) -> fdo::Result<T> {
        let (reply, answer) = async_channel::bounded(1);
        self.hand_on(request(reply))?;
        answer.recv().await.map_err(|_| put_away())
    }

    /// Asks what looks at files. A caller that gave up and asks again joins
    /// its first call while that still waits, unless something else was to
    /// change in between: files are looked at once.
    async fn look(&self, looks: Looks) -> fdo::Result<(u64, u64)> {
        let answer = {
            let mut last = self.last();
            match last.as_ref().filter(|(same, answer)| *same == looks && answer.peek().is_none()) {
                Some((_, answer)) => answer.clone(),
                None => {
                    let (reply, answer) = async_channel::bounded(1);
                    self.hand_on(match looks.clone() {
                        Looks::Add(shelf, paths) => Request::Add { shelf, paths, reply },
                        Looks::Moved(files) => Request::Moved { files, reply },
                    })?;
                    let answer = async move { answer.recv().await.ok() }.boxed().shared();
                    *last = Some((looks, answer.clone()));
                    answer
                }
            }
        };
        let landed = answer.await;
        // Its paths aren't kept past the answer.
        let mut last = self.last();
        if last.as_ref().is_some_and(|(_, answer)| answer.peek().is_some()) {
            *last = None;
        }
        drop(last);
        Ok(landed.ok_or_else(put_away)??)
    }
}

fn put_away() -> fdo::Error {
    fdo::Error::Failed("the shelf is being put away".into())
}

fn at_most(max: usize, n: usize) -> fdo::Result<()> {
    if n > max {
        return Err(fdo::Error::LimitsExceeded(format!("at most {max} at a time, not {n}")));
    }
    Ok(())
}

fn local(uri: &str) -> fdo::Result<PathBuf> {
    local_file(uri).ok_or_else(|| fdo::Error::InvalidArgs("not the URI of a file on this computer".into()))
}

#[zbus::interface(name = "org.mandara.Shelf1")]
impl Shelf1 {
    #[zbus(out_args("revision", "shelves"))]
    async fn list(&self) -> fdo::Result<(u64, Vec<Listed>)> {
        let (revision, shelves) = self.ask(|reply| Request::List { reply }).await?;
        let shelves = shelves.into_iter().map(|s| (s.id, s.minimized, s.files.into_iter().map(|f| (f.id, file_uri(&f.path), f.dir)).collect())).collect();
        Ok((revision, shelves))
    }

    #[zbus(out_args("revision", "on"))]
    async fn add(&self, shelf: u64, uris: Vec<String>) -> fdo::Result<(u64, u64)> {
        at_most(MAX_ADDED, uris.len())?;
        let paths = uris.iter().map(|uri| local(uri)).collect::<fdo::Result<Vec<PathBuf>>>()?;
        self.look(Looks::Add(shelf, paths)).await
    }

    #[zbus(out_args("revision"))]
    async fn remove(&self, items: Vec<u64>) -> fdo::Result<u64> {
        at_most(MAX_SHARED, items.len())?;
        let items = items.into_iter().collect();
        // Files added again after this aren't what was added before it.
        *self.last() = None;
        self.ask(|reply| Request::Remove { items, reply }).await
    }

    #[zbus(out_args("revision"))]
    async fn moved(&self, files: Vec<(String, String)>) -> fdo::Result<u64> {
        at_most(MAX_SHARED, files.len())?;
        let files = files.iter().map(|(from, to)| Ok((local(from)?, local(to)?))).collect::<fdo::Result<HashMap<PathBuf, PathBuf>>>()?;
        self.look(Looks::Moved(files)).await.map(|(revision, _)| revision)
    }

    #[zbus(signal)]
    async fn changed(emitter: &SignalEmitter<'_>, revision: u64) -> zbus::Result<()>;
}

// ── URIs ─────────────────────────────────────────────────────────────────

/// The file on this computer a URI names: an absolute path as it is, never
/// one through `.` or `..`.
fn local_file(uri: &str) -> Option<PathBuf> {
    use std::os::unix::ffi::OsStrExt as _;
    let path = file_uri_path(uri)?;
    let bytes = path.as_os_str().as_bytes();
    let dots = bytes.split(|b| *b == b'/').any(|name| name == b"." || name == b"..");
    let named = path.components().any(|c| matches!(c, Component::Normal(_)));
    (named && !dots && !bytes.contains(&0)).then(|| path.components().collect())
}

/// A `file://` URI's path (percent-decoded), or `None` for other URIs.
pub fn file_uri_path(uri: &str) -> Option<PathBuf> {
    let rest = uri.strip_prefix("file://")?;
    // `file://host/path`: only the local host.
    let path = if rest.starts_with('/') { rest } else { rest.strip_prefix("localhost").filter(|p| p.starts_with('/'))? };
    let bytes = percent_decode(path)?;
    use std::os::unix::ffi::OsStringExt as _;
    Some(PathBuf::from(std::ffi::OsString::from_vec(bytes)))
}

fn percent_decode(s: &str) -> Option<Vec<u8>> {
    let b = s.as_bytes();
    let mut out = Vec::with_capacity(b.len());
    let mut i = 0;
    while i < b.len() {
        if b[i] == b'%' {
            let hex = std::str::from_utf8(b.get(i + 1..i + 3)?).ok()?;
            out.push(u8::from_str_radix(hex, 16).ok()?);
            i += 3;
        } else {
            out.push(b[i]);
            i += 1;
        }
    }
    Some(out)
}

/// `path` as a `file://` URI (RFC 8089, percent-encoded).
pub fn file_uri(path: &Path) -> String {
    use std::os::unix::ffi::OsStrExt as _;
    let mut out = String::from("file://");
    for &byte in path.as_os_str().as_bytes() {
        if byte.is_ascii_alphanumeric() || b"-._~/!$&'()*+,;=:@".contains(&byte) {
            out.push(byte as char);
        } else {
            out.push_str(&format!("%{byte:02X}"));
        }
    }
    out
}

#[cfg(test)]
mod tests;
