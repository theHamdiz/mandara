//! Installing and removing any number of fonts: an unbounded list worked
//! off by a few threads.
//!
//! Threads exist only while there is work. Downloads stream to disk through
//! one small buffer each, so the number of fonts waiting costs a list entry
//! and nothing more. Watchers get an event when a family changes state;
//! while bytes arrive they get at most one [`Event::Progress`] every
//! [`PROGRESS_EVERY`] in total, and ask [`Queue::running`] for the numbers.

use std::collections::{HashMap, VecDeque};
use std::path::PathBuf;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::time::{Duration, Instant};

use mandara_i18n::{t, tf};
use parking_lot::Mutex;
use serde::{Deserialize, Serialize};

use super::import::{self, Report};
use super::left::Left;
use super::net::{Expect, Net};
use super::source::{self, Sources};
use super::store::{Installed, InstalledFile, Removed, Store};
use super::verify;
use super::view::{FamilyRef, Library};
use crate::models::STOPPED;

/// Families worked on at the same time.
pub const CONCURRENT: usize = 3;
/// Shortest time between two progress events.
pub const PROGRESS_EVERY: Duration = Duration::from_millis(200);
/// Space left free on the disk besides the font itself.
const SPARE_SPACE: u64 = 64 << 20;

/// A family of a source.
#[derive(Clone, Debug, PartialEq, Eq, Hash, PartialOrd, Ord, Serialize, Deserialize)]
pub struct Key {
    pub source: String,
    pub family: String,
}

impl Key {
    /// Names an import: by its first file, and apart from every other
    /// import, one with a file of the same name included.
    pub fn import(paths: &[PathBuf]) -> Self {
        use sha2::Digest as _;
        use std::os::unix::ffi::OsStrExt as _;
        let mut hash = sha2::Sha256::new();
        for path in paths {
            hash.update((path.as_os_str().len() as u64).to_le_bytes());
            hash.update(path.as_os_str().as_bytes());
        }
        let first = paths.first().and_then(|p| p.file_name()).map(|n| n.to_string_lossy().into_owned()).unwrap_or_default();
        Self {
            source: format!("{}:{}", super::store::FROM_FILES, crate::models::hex(&hash.finalize())),
            family: if paths.len() > 1 { format!("{first} (+{})", paths.len() - 1) } else { first },
        }
    }
}

/// What to do with a family.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum Work {
    Install,
    Remove,
    /// Fonts from the person's own files; the key only names the job.
    Import(Vec<PathBuf>),
}

/// How a job ended.
#[derive(Debug)]
pub enum Outcome {
    Installed(Installed),
    Removed(Removed),
    Imported(Report),
    Failed(String),
    Cancelled,
}

#[derive(Debug)]
pub enum Event {
    Started(Arc<Key>),
    /// Bytes arrived for a running job.
    Progress,
    Finished(Arc<Key>, Box<Outcome>),
    /// Every waiting job was taken off the list.
    Cancelled,
    /// Everything is done; whether any font came or went.
    Idle { changed: bool },
}

/// Where a job stands.
#[derive(Clone, Debug, PartialEq)]
pub enum JobState {
    Waiting,
    Running { done: u64, total: u64, removing: bool },
    Failed(Arc<str>),
}

/// The whole list, summed up.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Summary {
    pub waiting: usize,
    pub running: usize,
    pub failed: usize,
    /// Jobs finished since the list was last empty, and all of them.
    pub finished: usize,
    pub jobs: usize,
    /// Whether what is left only removes fonts.
    pub removing: bool,
    pub bytes_done: u64,
    pub bytes: u64,
}

impl Summary {
    pub fn active(&self) -> bool {
        self.waiting + self.running > 0
    }
}

struct Job {
    key: Arc<Key>,
    work: Work,
    bytes: u64,
}

struct Running {
    key: Arc<Key>,
    stop: Arc<AtomicBool>,
    done: Arc<AtomicU64>,
    bytes: u64,
    work: Work,
}

enum Status {
    Waiting,
    Running,
    Failed(Job, Arc<str>),
}

#[derive(Default)]
struct Inner {
    waiting: VecDeque<Job>,
    running: Vec<Running>,
    states: HashMap<Arc<Key>, Status>,
    workers: usize,
    finished: usize,
    jobs: usize,
    bytes_done: u64,
    bytes: u64,
    changed: bool,
}

/// Where the queue reads and writes.
#[derive(Clone)]
pub struct Env {
    pub store: Store,
    /// Folder of the catalogues.
    pub catalogs: PathBuf,
    /// Added index addresses.
    pub added: Vec<String>,
    pub net: Net,
    /// Notes what was left to do when Studio closed.
    pub left: PathBuf,
}

impl Env {
    /// The person's real folders and the default servers.
    pub fn current(added: Vec<String>) -> Self {
        Self { store: Store::default(), catalogs: source::cache_dir(), added, net: Net::default(), left: mandara_config::paths::state_dir().join("fonts-left.json") }
    }

    pub fn sources(&self) -> Sources<'_> {
        Sources { dir: &self.catalogs, added: &self.added }
    }
}

struct Shared {
    env: Env,
    /// Added index addresses as they are now; the ones in `env` are from
    /// when the queue began.
    added: Mutex<Vec<String>>,
    inner: Mutex<Inner>,
    /// The catalogues, open only while something is installed.
    library: Mutex<Option<Arc<Library>>>,
    events: async_channel::Sender<Event>,
    since: Instant,
    /// When progress was last told, in milliseconds after `since`.
    told: AtomicU64,
}

/// The list of jobs. Dropping it cancels what is left.
pub struct Queue(Arc<Shared>);

impl Drop for Queue {
    fn drop(&mut self) {
        self.cancel_all();
    }
}

impl Queue {
    pub fn new(env: Env) -> (Self, async_channel::Receiver<Event>) {
        let (events, rx) = async_channel::unbounded();
        let added = Mutex::new(env.added.clone());
        (Self(Arc::new(Shared { env, added, inner: Mutex::default(), library: Mutex::default(), events, since: Instant::now(), told: AtomicU64::new(0) })), rx)
    }

    pub fn env(&self) -> &Env {
        &self.0.env
    }

    /// The added index addresses to look fonts up in from now on.
    pub fn set_sources(&self, added: Vec<String>) {
        *self.0.added.lock() = added;
        self.0.library.lock().take();
    }

    /// Adds jobs of `bytes` each to the end of the list. A family already
    /// waiting or worked on is left as it is; one that failed is tried
    /// again.
    pub fn add(&self, jobs: impl IntoIterator<Item = (Key, Work, u64)>) {
        // The lists may have been fetched again since they were opened.
        self.0.library.lock().take();
        let mut inner = self.0.inner.lock();
        if inner.waiting.is_empty() && inner.running.is_empty() {
            (inner.finished, inner.jobs, inner.bytes_done, inner.bytes) = (0, 0, 0, 0);
        }
        for (key, work, bytes) in jobs {
            if matches!(inner.states.get(&key), Some(Status::Waiting | Status::Running)) {
                continue;
            }
            let key = Arc::new(key);
            inner.states.insert(key.clone(), Status::Waiting);
            inner.jobs += 1;
            inner.bytes += bytes;
            inner.waiting.push_back(Job { key, work, bytes });
        }
        while inner.workers < CONCURRENT.min(inner.waiting.len() + inner.running.len()) {
            let shared = self.0.clone();
            match std::thread::Builder::new().name("mandara-font-install".into()).spawn(move || shared.work()) {
                Ok(_) => inner.workers += 1,
                Err(e) => {
                    tracing::warn!("font install thread: {e}");
                    break;
                }
            }
        }
    }

    /// Stops a job, or takes it off the list.
    pub fn cancel(&self, key: &Key) {
        let mut inner = self.0.inner.lock();
        if let Some(running) = inner.running.iter().find(|r| *r.key == *key) {
            running.stop.store(true, Ordering::Release);
            return;
        }
        if matches!(inner.states.get(key), Some(Status::Waiting))
            && let Some(at) = inner.waiting.iter().position(|j| *j.key == *key)
            && let Some(job) = inner.waiting.remove(at)
        {
            inner.leave_out(&job);
            let _ = self.0.events.try_send(Event::Finished(job.key, Box::new(Outcome::Cancelled)));
        }
    }

    pub fn cancel_all(&self) {
        let mut inner = self.0.inner.lock();
        for running in &inner.running {
            running.stop.store(true, Ordering::Release);
        }
        let waiting = std::mem::take(&mut inner.waiting);
        for job in &waiting {
            inner.leave_out(job);
        }
        if !waiting.is_empty() {
            let _ = self.0.events.try_send(Event::Cancelled);
        }
    }

    /// Starts nothing new: the running jobs end, the waiting ones are taken
    /// off. Returns every job that isn't done, the running and failed ones
    /// included.
    pub fn finish(&self) -> Vec<Left> {
        let mut inner = self.0.inner.lock();
        let waiting = std::mem::take(&mut inner.waiting);
        for job in &waiting {
            inner.leave_out(job);
        }
        if !waiting.is_empty() {
            let _ = self.0.events.try_send(Event::Cancelled);
        }
        let mut out: Vec<Left> = inner.running.iter().map(|r| Left { key: (*r.key).clone(), work: r.work.clone(), bytes: r.bytes }).collect();
        let failed = inner.states.values().filter_map(|status| if let Status::Failed(job, _) = status { Some(job) } else { None });
        out.extend(waiting.iter().chain(failed).map(|job| Left { key: (*job.key).clone(), work: job.work.clone(), bytes: job.bytes }));
        out
    }

    /// Lists jobs an earlier run left as failed, because of `why`, so they
    /// can be tried again.
    pub fn add_failed(&self, left: Vec<Left>, why: &str) {
        let why: Arc<str> = why.into();
        let mut inner = self.0.inner.lock();
        for Left { key, work, bytes } in left {
            let key = Arc::new(key);
            inner.states.entry(key.clone()).or_insert_with(|| Status::Failed(Job { key, work, bytes }, why.clone()));
        }
    }

    /// Tries failed jobs again: one, or all.
    pub fn retry(&self, key: Option<&Key>) {
        let failed = self.take_failed(key);
        self.add(failed.into_iter().map(|job| ((*job.key).clone(), job.work, job.bytes)));
    }

    /// Forgets failed jobs: one, or all.
    pub fn dismiss(&self, key: Option<&Key>) {
        self.take_failed(key);
    }

    fn take_failed(&self, key: Option<&Key>) -> Vec<Job> {
        let mut inner = self.0.inner.lock();
        let mut out: Vec<Job> = inner.states.extract_if(|k, status| matches!(status, Status::Failed(..)) && key.is_none_or(|key| **k == *key)).filter_map(|(_, status)| if let Status::Failed(job, _) = status { Some(job) } else { None }).collect();
        out.sort_by(|a, b| a.key.cmp(&b.key));
        out
    }

    /// Where the job for `key` stands, when there is one.
    pub fn state(&self, key: &Key) -> Option<JobState> {
        let inner = self.0.inner.lock();
        Some(match inner.states.get(key)? {
            Status::Waiting => JobState::Waiting,
            Status::Running => inner.running.iter().find(|r| *r.key == *key)?.state(),
            Status::Failed(_, why) => JobState::Failed(why.clone()),
        })
    }

    /// The running jobs and their progress.
    pub fn running(&self) -> Vec<(Arc<Key>, JobState)> {
        self.0.inner.lock().running.iter().map(|r| (r.key.clone(), r.state())).collect()
    }

    /// Failed jobs and why.
    pub fn failed(&self) -> Vec<(Arc<Key>, Arc<str>)> {
        let inner = self.0.inner.lock();
        let mut out: Vec<_> = inner.states.iter().filter_map(|(key, status)| if let Status::Failed(_, why) = status { Some((key.clone(), why.clone())) } else { None }).collect();
        out.sort();
        out
    }

    pub fn summary(&self) -> Summary {
        let inner = self.0.inner.lock();
        Summary {
            waiting: inner.waiting.len(),
            running: inner.running.len(),
            failed: inner.states.values().filter(|s| matches!(s, Status::Failed(..))).count(),
            finished: inner.finished,
            jobs: inner.jobs,
            removing: inner.waiting.iter().all(|job| job.work == Work::Remove) && inner.running.iter().all(|r| r.work == Work::Remove) && inner.waiting.len() + inner.running.len() > 0,
            bytes_done: inner.bytes_done + inner.running.iter().map(|r| r.done.load(Ordering::Relaxed)).sum::<u64>(),
            bytes: inner.bytes,
        }
    }
}

impl Running {
    fn state(&self) -> JobState {
        JobState::Running { done: self.done.load(Ordering::Relaxed), total: self.bytes, removing: self.work == Work::Remove }
    }
}

impl Inner {
    /// Takes a cancelled job out of the totals.
    fn leave_out(&mut self, job: &Job) {
        self.states.remove(&job.key);
        self.jobs = self.jobs.saturating_sub(1);
        self.bytes = self.bytes.saturating_sub(job.bytes);
    }
}

impl Shared {
    /// A worker thread: jobs until none are left.
    fn work(self: Arc<Self>) {
        while let Some((job, stop, done)) = self.next() {
            let _ = self.events.try_send(Event::Started(job.key.clone()));
            let outcome = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| self.run(&job, &stop, &done)))
                .unwrap_or_else(|_| Err(t("Something went wrong with this font").into()))
                .unwrap_or_else(|why| if stop.load(Ordering::Acquire) || why == STOPPED { Outcome::Cancelled } else { Outcome::Failed(why) });
            self.finish(job, outcome);
        }
    }

    /// The next job, or `None` after which this thread must end.
    fn next(&self) -> Option<(Job, Arc<AtomicBool>, Arc<AtomicU64>)> {
        let mut inner = self.inner.lock();
        if let Some(job) = inner.waiting.pop_front() {
            let (stop, done) = (Arc::new(AtomicBool::new(false)), Arc::new(AtomicU64::new(0)));
            inner.running.push(Running { key: job.key.clone(), stop: stop.clone(), done: done.clone(), bytes: job.bytes, work: job.work.clone() });
            inner.states.insert(job.key.clone(), Status::Running);
            return Some((job, stop, done));
        }
        inner.workers -= 1;
        if inner.workers > 0 {
            return None;
        }
        let changed = std::mem::take(&mut inner.changed);
        drop(inner);
        self.library.lock().take();
        self.env.store.sweep();
        if changed {
            self.env.store.refresh_fontconfig();
        }
        let _ = self.events.try_send(Event::Idle { changed });
        crate::memory::request_trim();
        None
    }

    fn finish(&self, job: Job, outcome: Outcome) {
        let mut inner = self.inner.lock();
        inner.running.retain(|r| r.key != job.key);
        let key = job.key.clone();
        match &outcome {
            Outcome::Cancelled => inner.leave_out(&job),
            Outcome::Failed(why) => {
                // Some of its files may be gone already.
                inner.changed |= job.work == Work::Remove;
                inner.finished += 1;
                inner.bytes_done += job.bytes;
                inner.states.insert(key.clone(), Status::Failed(job, why.as_str().into()));
            }
            Outcome::Installed(_) | Outcome::Removed(_) | Outcome::Imported(_) => {
                inner.finished += 1;
                inner.bytes_done += job.bytes;
                inner.changed = true;
                inner.states.remove(&key);
            }
        }
        drop(inner);
        let _ = self.events.try_send(Event::Finished(key, Box::new(outcome)));
    }

    /// Tells the watchers about progress, unless that just happened.
    fn tell(&self) {
        let now = self.since.elapsed().as_millis() as u64;
        let last = self.told.load(Ordering::Relaxed);
        if now.saturating_sub(last) >= PROGRESS_EVERY.as_millis() as u64 && self.told.compare_exchange(last, now, Ordering::Relaxed, Ordering::Relaxed).is_ok() {
            let _ = self.events.try_send(Event::Progress);
        }
    }

    fn run(&self, job: &Job, stop: &AtomicBool, done: &AtomicU64) -> Result<Outcome, String> {
        let store = &self.env.store;
        match &job.work {
            Work::Remove => store.remove(&job.key.source, &job.key.family).map(Outcome::Removed),
            Work::Import(paths) => import::import(store, paths, stop).map(Outcome::Imported),
            Work::Install => self.install(&job.key, stop, done).map(Outcome::Installed),
        }
    }

    fn library(&self) -> Arc<Library> {
        self.library.lock().get_or_insert_with(|| Arc::new(Sources { dir: &self.env.catalogs, added: &self.added.lock() }.open())).clone()
    }

    fn install(&self, key: &Key, stop: &AtomicBool, done: &AtomicU64) -> Result<Installed, String> {
        let (store, net) = (&self.env.store, &self.env.net);
        let library = self.library();
        let missing = || tf("{font} isn't in the font library", &[("font", &key.family)]);
        let (at, meta) = library.catalogs().iter().map(|c| c.meta()).enumerate().find(|(_, m)| m.id == key.source).ok_or_else(missing)?;
        let row = library.catalogs()[at].find(&key.family).ok_or_else(missing)?;
        let detail = library.detail(FamilyRef::new(at, row)).map_err(|e| e.to_string())?;
        let mut staged = store.stage(Installed {
            family: detail.family.clone(),
            source: meta.id.clone(),
            source_name: meta.name.clone(),
            revision: detail.rev.clone().unwrap_or_else(|| meta.rev.clone()),
            designer: detail.designer.clone(),
            license: detail.license.clone(),
            ..Installed::default()
        })?;
        if let Ok(disk) = rustix::fs::statvfs(store.root())
            && disk.f_bavail.saturating_mul(disk.f_frsize) < detail.size().saturating_add(SPARE_SPACE)
        {
            return Err(t("There isn't enough free space for this font").into());
        }
        let mut before = 0;
        for file in &detail.files {
            let (to, name) = staged.slot(&file.path);
            let urls = source::file_urls(net, &meta, &detail, &file.path);
            net.verified(&urls, &to, Expect { size: file.size, sha256: &file.sha256 }, stop, &mut |bytes| {
                done.store(before + bytes, Ordering::Relaxed);
                self.tell();
            })?;
            before += file.size;
            for face in verify::faces(&to)? {
                staged.name(&face.family);
            }
            staged.add(InstalledFile { name, size: file.size, sha256: file.sha256.clone(), license: false });
        }
        if let Some(license) = &detail.license_file {
            let (to, name) = staged.slot(&license.path);
            let urls = source::file_urls(net, &meta, &detail, &license.path);
            match net.verified(&urls, &to, Expect { size: license.size, sha256: &license.sha256 }, stop, &mut |_| {}) {
                Ok(()) => staged.add(InstalledFile { name, size: license.size, sha256: license.sha256.clone(), license: true }),
                Err(e) if e == STOPPED => return Err(e),
                Err(e) => tracing::info!("licence text of {}: {e}", detail.family),
            }
        }
        if stop.load(Ordering::Acquire) {
            return Err(STOPPED.into());
        }
        store.commit(staged, false)
    }
}

/// Runs `jobs` to the end on the calling thread's time and returns how
/// each ended (for commands).
pub fn run(env: Env, jobs: Vec<(Key, Work, u64)>) -> Vec<(Arc<Key>, Outcome)> {
    let mut out = Vec::with_capacity(jobs.len());
    if jobs.is_empty() {
        return out;
    }
    let (queue, events) = Queue::new(env);
    queue.add(jobs);
    while let Ok(event) = events.recv_blocking() {
        match event {
            Event::Finished(key, outcome) => out.push((key, *outcome)),
            Event::Idle { .. } => break,
            Event::Started(_) | Event::Progress | Event::Cancelled => {}
        }
    }
    out
}
