//! Looking at files that may be on a drive that doesn't answer (a network
//! share whose server is gone, a disk that hangs): each file gets an answer
//! of its own, and one that hangs holds back no other.
//!
//! Files are looked at one after another on a thread that ends with them.
//! Each name on a file's way is entered knowing which mount it is on, links
//! followed one by one, so when a file takes too long it is known which
//! drive holds the thread: that thread is given up, another goes on with the
//! rest, and what is on that drive is passed over until the first is let go.

// AI agents: follow the rules for plugin code in docs/performance.md.

use std::collections::HashSet;
use std::ffi::OsString;
use std::path::{Component, Path, PathBuf};
use std::sync::{Arc, Mutex, PoisonError};
use std::time::{Duration, Instant};

use mandara_services::{mountinfo, runtime};

/// Threads a drive may hold at once. With so many, nothing is looked at.
const MOST_HELD: usize = 4;
/// Links followed on one file's way, as many as the kernel follows.
const LINKS: usize = 40;

/// How long is waited for one file, and for all those of a call.
#[derive(Clone, Copy, Debug)]
pub struct Patience {
    pub file: Duration,
    pub call: Duration,
}

/// Where a thread is: the mount it last entered.
type At = Arc<Mutex<PathBuf>>;

fn mount(at: &At) -> PathBuf {
    at.lock().unwrap_or_else(PoisonError::into_inner).clone()
}

/// A thread given up on.
struct Held {
    at: At,
    /// When its file has had its time. Until then it may only have been begun
    /// late in a call; after that, the drive it is at hangs.
    due: Instant,
    /// Closed once it has ended.
    ended: async_channel::Receiver<()>,
}

pub struct Reach {
    patience: Patience,
    held: Vec<Held>,
}

impl Reach {
    pub fn new(patience: Patience) -> Self {
        Self { patience, held: Vec::new() }
    }

    /// Itself, to be used elsewhere: what it knows goes with it.
    pub fn lend(&mut self) -> Self {
        Self { patience: self.patience, held: std::mem::take(&mut self.held) }
    }

    /// What `look` finds at each of `paths`, in their order: `None` where the
    /// drive didn't answer, or there was no time left. What is found after
    /// that is dropped, and nothing more is begun.
    pub async fn look<T: Send + 'static>(&mut self, paths: Vec<PathBuf>, look: impl Fn(&Path) -> T + Send + Sync + 'static) -> Vec<Option<T>> {
        let begun = Instant::now();
        let mut found: Vec<Option<T>> = Vec::with_capacity(paths.len());
        let work = Arc::new((paths, look));
        while found.len() < work.0.len() {
            self.held.retain(|held| !held.ended.is_closed());
            // A file begun late in the call before gets the rest of its time
            // first: another thread would only be held by the same drive.
            let now = Instant::now();
            if let Some(held) = self.held.iter().find(|held| held.due > now) {
                let (left, rest) = (self.patience.call.saturating_sub(begun.elapsed()), held.due - now);
                if runtime::timeout(left.min(rest), held.ended.recv()).await.is_none() && left <= rest {
                    break;
                }
                continue;
            }
            if self.held.len() >= MOST_HELD {
                break;
            }
            let hung: Vec<PathBuf> = self.held.iter().map(|held| mount(&held.at)).collect();
            let at = At::default();
            // Room for one: a thread whose finds nobody takes goes no further.
            let (finds, taken) = async_channel::bounded(1);
            let (runs, ended) = async_channel::bounded(1);
            let started = std::thread::Builder::new().name("mandara-shelf".into()).spawn({
                let (work, at, first) = (work.clone(), at.clone(), found.len());
                move || {
                    let _runs = runs;
                    let (paths, look) = &*work;
                    let Some(mut way) = Way::new(at, hung) else { return };
                    for path in &paths[first..] {
                        let find = way.reaches(path).then(|| look(path));
                        if finds.send_blocking(find).is_err() {
                            return;
                        }
                    }
                }
            });
            if let Err(e) = started {
                tracing::warn!("stash: no thread to look at files: {e}");
                break;
            }
            while found.len() < work.0.len() {
                let asked = Instant::now();
                let left = self.patience.call.saturating_sub(asked - begun);
                match runtime::timeout(left.min(self.patience.file), taken.recv()).await {
                    Some(Ok(find)) => found.push(find),
                    // It couldn't begin.
                    Some(Err(_)) => return fill(found, work.0.len()),
                    None => {
                        let hangs = left > self.patience.file;
                        let due = if hangs { Instant::now() } else { asked + self.patience.file };
                        self.held.push(Held { at, due, ended });
                        if !hangs {
                            return fill(found, work.0.len());
                        }
                        found.push(None);
                        break;
                    }
                }
            }
        }
        fill(found, work.0.len())
    }
}

fn fill<T>(mut found: Vec<Option<T>>, to: usize) -> Vec<Option<T>> {
    found.resize_with(to, || None);
    found
}

/// The ways to files, walked name by name.
struct Way {
    mounts: HashSet<PathBuf>,
    /// Mounts that hold a thread.
    hung: Vec<PathBuf>,
    at: At,
    /// The last folder walked to, as named and as it is without links: the
    /// next file is often in it too.
    last: Option<(PathBuf, PathBuf)>,
}

impl Way {
    fn new(at: At, hung: Vec<PathBuf>) -> Option<Self> {
        match mountinfo::points() {
            Ok(mounts) => Some(Self { mounts, hung, at, last: None }),
            Err(e) => {
                tracing::warn!("stash: the mounts can't be read: {e}");
                None
            }
        }
    }

    /// Notes the mount `path` is on as where this thread is, unless that one
    /// hangs.
    fn enter(&self, path: &Path) -> bool {
        let mount = path.ancestors().find(|above| self.mounts.contains(*above)).unwrap_or(Path::new("/"));
        if self.hung.iter().any(|hung| hung == mount) {
            return false;
        }
        let mut at = self.at.lock().unwrap_or_else(PoisonError::into_inner);
        if *at != mount {
            *at = mount.to_path_buf();
        }
        true
    }

    /// Whether the file at `path` can be looked at: nothing on its way, nor
    /// what it leads to, is on a mount that hangs. Hangs itself on one not
    /// known to, which [`Self::at`] then names.
    fn reaches(&mut self, path: &Path) -> bool {
        let (Some(folder), Some(name)) = (path.parent(), path.file_name()) else { return self.walk("/".into(), path).is_some() };
        let known = self.last.take().filter(|(named, _)| named == folder);
        let Some((named, real)) = known.or_else(|| Some((folder.to_path_buf(), self.walk("/".into(), folder)?))) else { return false };
        let reached = self.walk(real.clone(), Path::new(name)).is_some();
        self.last = Some((named, real));
        reached
    }

    /// From `at`, a folder without links on its way, along `path`: where that
    /// leads, or `None` onto a mount that hangs. A name that isn't there is
    /// walked past: who looks at the file finds it missing.
    fn walk(&self, mut at: PathBuf, path: &Path) -> Option<PathBuf> {
        let mut left: Vec<OsString> = Vec::new();
        let push = |left: &mut Vec<OsString>, path: &Path| left.extend(path.components().rev().filter(|c| matches!(c, Component::Normal(_) | Component::ParentDir)).map(|c| c.as_os_str().to_owned()));
        push(&mut left, path);
        let mut links = 0;
        while let Some(name) = left.pop() {
            if name == ".." {
                at.pop();
                continue;
            }
            at.push(name);
            if !self.enter(&at) {
                return None;
            }
            let Ok(target) = std::fs::read_link(&at) else { continue };
            links += 1;
            if links > LINKS {
                break;
            }
            if target.is_absolute() {
                at = "/".into();
            } else {
                at.pop();
            }
            push(&mut left, &target);
        }
        Some(at)
    }
}

#[cfg(test)]
#[path = "reach_tests.rs"]
mod tests;
