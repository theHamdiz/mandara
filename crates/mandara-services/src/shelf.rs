//! The desktop's shelf on the session bus: `sh.mandara.Shelf1` at
//! `/sh/mandara/Shelf1`, through which a file manager's own shelf and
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
use zbus::zvariant::OwnedValue;

use crate::runtime::{self, Backoff};

/// The well-known name, and the interface's.
pub const NAME: &str = "sh.mandara.Shelf1";
pub const PATH: &str = "/sh/mandara/Shelf1";
/// Most files one `Add` may bring.
pub const MAX_ADDED: usize = 500;
/// Most files the shelves share, and most a `Remove` or a `Moved` names.
pub const MAX_SHARED: usize = 5_000;

/// Longest URI taken: a path's most bytes, each percent-encoded, after
/// `file://localhost`.
const MAX_URI: usize = 16 + 3 * 4096;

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

/// The open shelves, as listed.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Listing {
    pub revision: u64,
    /// They hold more files than are listed.
    pub cut: bool,
    pub shelves: Vec<SharedShelf>,
}

/// What became of one file a call named.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Outcome {
    /// Put on a shelf.
    Added,
    /// Already on one; not added again.
    Held,
    /// Its items are where it is now.
    Moved,
    /// No shelf had it where it was.
    Unheld,
    /// Nothing is there.
    Missing,
    /// The shelves share as many files as they may.
    Full,
    /// Its drive didn't answer in time: nothing was done, and nothing will
    /// be. It may be asked again.
    Unreachable,
    /// Not the URI of a file on this computer, or a file named before in the
    /// same call as going elsewhere.
    Invalid,
}

impl Outcome {
    /// Its name on the bus.
    pub fn name(self) -> &'static str {
        match self {
            Self::Added => "added",
            Self::Held => "held",
            Self::Moved => "moved",
            Self::Unheld => "unheld",
            Self::Missing => "missing",
            Self::Full => "full",
            Self::Unreachable => "unreachable",
            Self::Invalid => "invalid",
        }
    }
}

/// What became of a file to add, and where it is: its shelf and its item
/// there (0: on none).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Landed {
    pub outcome: Outcome,
    pub shelf: u64,
    pub item: u64,
}

impl From<Outcome> for Landed {
    /// On no shelf.
    fn from(outcome: Outcome) -> Self {
        Self { outcome, shelf: 0, item: 0 }
    }
}

/// No open shelf has the id a call names.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct NoSuchShelf;

/// What a call that names files did: the revision then, and what became of
/// each file, in the order they were named.
pub type Done<T> = (u64, Vec<T>);

/// A call, already checked, to answer once it is done: what `List` says
/// next includes it. They are to be done in the order they arrive, each
/// before the next is begun. One dropped unanswered fails for its caller.
#[derive(Debug)]
pub enum Request {
    List { reply: Sender<Listing> },
    /// Files for `shelf` (0: the newest open one).
    Add { shelf: u64, paths: Vec<PathBuf>, reply: Sender<Result<Done<Landed>, NoSuchShelf>> },
    Remove { items: HashSet<u64>, reply: Sender<u64> },
    /// Files that are elsewhere now: where each was, once, and where it is
    /// (`None`: nowhere a shelf can follow it to).
    Moved { files: Vec<(PathBuf, Option<PathBuf>)>, reply: Sender<Done<Outcome>> },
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

/// What a shelf or a file says besides, by name: nothing yet. A reader
/// passes over the names it doesn't know.
type More = HashMap<String, OwnedValue>;

/// A file as listed: its id, URI, whether a folder, and what else it says.
type ListedFile = (u64, String, bool, More);

/// A shelf as listed: its id, whether it is minimized, what else it says,
/// and its files.
type Listed = (u64, bool, More, Vec<ListedFile>);

/// A call that looks at files.
#[derive(Clone, PartialEq, Eq)]
enum Looks {
    Add(u64, Vec<PathBuf>),
    Moved(Vec<(PathBuf, Option<PathBuf>)>),
}

/// The answer to one, for everyone who asked the same (`None`: put away).
/// That to a `Moved` names no shelf.
type Answer = Shared<BoxFuture<'static, Option<Result<Done<Landed>, NoSuchShelf>>>>;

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
    async fn look(&self, looks: Looks) -> fdo::Result<Done<Landed>> {
        let answer = {
            let mut last = self.last();
            match last.as_ref().filter(|(same, answer)| *same == looks && answer.peek().is_none()) {
                Some((_, answer)) => answer.clone(),
                None => {
                    let answer = match looks.clone() {
                        Looks::Add(shelf, paths) => {
                            let (reply, answer) = async_channel::bounded(1);
                            self.hand_on(Request::Add { shelf, paths, reply })?;
                            async move { answer.recv().await.ok() }.boxed()
                        }
                        Looks::Moved(files) => {
                            let (reply, answer) = async_channel::bounded(1);
                            self.hand_on(Request::Moved { files, reply })?;
                            async move { answer.recv().await.ok().map(|(revision, files)| Ok((revision, files.into_iter().map(Landed::from).collect()))) }.boxed()
                        }
                    }
                    .shared();
                    *last = Some((looks, answer.clone()));
                    answer
                }
            }
        };
        let done = answer.await;
        // Its paths aren't kept past the answer.
        let mut last = self.last();
        if last.as_ref().is_some_and(|(_, answer)| answer.peek().is_some()) {
            *last = None;
        }
        drop(last);
        done.ok_or_else(put_away)?.map_err(|NoSuchShelf| fdo::Error::InvalidArgs("no open shelf has that id".into()))
    }
}

/// `done` of the files that were asked about, with `Invalid` in the places
/// (`false` in `valid`) of those that weren't.
fn in_places(valid: &[bool], done: Vec<Landed>) -> Vec<Landed> {
    let mut done = done.into_iter();
    // A holder that answers for fewer did nothing with the rest.
    valid.iter().map(|valid| if *valid { done.next().unwrap_or(Outcome::Unreachable.into()) } else { Outcome::Invalid.into() }).collect()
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

#[zbus::interface(name = "sh.mandara.Shelf1")]
impl Shelf1 {
    #[zbus(out_args("revision", "cut", "shelves"))]
    async fn list(&self) -> fdo::Result<(u64, bool, Vec<Listed>)> {
        let listing = self.ask(|reply| Request::List { reply }).await?;
        let file = |f: SharedFile| (f.id, file_uri(&f.path), f.dir, More::new());
        let shelves = listing.shelves.into_iter().map(|s| (s.id, s.minimized, More::new(), s.files.into_iter().map(file).collect())).collect();
        Ok((listing.revision, listing.cut, shelves))
    }

    #[zbus(out_args("revision", "files"))]
    async fn add(&self, shelf: u64, uris: Vec<String>) -> fdo::Result<(u64, Vec<(&'static str, u64, u64)>)> {
        at_most(MAX_ADDED, uris.len())?;
        let paths: Vec<Option<PathBuf>> = uris.iter().map(|uri| local_file(uri)).collect();
        let valid: Vec<bool> = paths.iter().map(Option::is_some).collect();
        let (revision, done) = self.look(Looks::Add(shelf, paths.into_iter().flatten().collect())).await?;
        Ok((revision, in_places(&valid, done).into_iter().map(|l| (l.outcome.name(), l.shelf, l.item)).collect()))
    }

    #[zbus(out_args("revision"))]
    async fn remove(&self, items: Vec<u64>) -> fdo::Result<u64> {
        at_most(MAX_SHARED, items.len())?;
        let items = items.into_iter().collect();
        // Files added again after this aren't what was added before it.
        *self.last() = None;
        self.ask(|reply| Request::Remove { items, reply }).await
    }

    #[zbus(out_args("revision", "files"))]
    async fn moved(&self, files: Vec<(String, String)>) -> fdo::Result<(u64, Vec<&'static str>)> {
        at_most(MAX_SHARED, files.len())?;
        // Each file once: said again it is the same answer, said to be
        // elsewhere too it isn't one.
        let mut places: HashMap<PathBuf, usize> = HashMap::with_capacity(files.len());
        let mut moves: Vec<(PathBuf, Option<PathBuf>)> = Vec::with_capacity(files.len());
        let at: Vec<Option<usize>> = files
            .iter()
            .map(|(from, to)| {
                let (from, to) = (local_file(from)?, local_file(to));
                let place = *places.entry(from.clone()).or_insert(moves.len());
                if place == moves.len() {
                    moves.push((from, to));
                    return Some(place);
                }
                (moves[place].1 == to).then_some(place)
            })
            .collect();
        drop(places);
        let (revision, done) = self.look(Looks::Moved(moves)).await?;
        let became = |place: Option<usize>| place.map_or(Outcome::Invalid, |place| done.get(place).map_or(Outcome::Unreachable, |l| l.outcome));
        Ok((revision, at.into_iter().map(|place| became(place).name()).collect()))
    }

    #[zbus(signal)]
    async fn changed(emitter: &SignalEmitter<'_>, revision: u64) -> zbus::Result<()>;
}

// ── URIs ─────────────────────────────────────────────────────────────────

/// The file on this computer a URI names: an absolute path as it is, never
/// one through `.` or `..`.
fn local_file(uri: &str) -> Option<PathBuf> {
    use std::os::unix::ffi::OsStrExt as _;
    if uri.len() > MAX_URI {
        return None;
    }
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
