//! The shelves shared with the Files app: while Stash runs, their files are
//! served as `org.mandara.Shelf1` ([`mandara_services::shelf`]), so a file
//! manager with a shelf of its own shows the same files, and what it adds,
//! takes off or renames is so here too.
//!
//! Every change of a shelf goes through [`super::change`], which asks here
//! whether what is shared changed ([`tell`]): moving, resizing or restyling
//! a shelf says nothing to anyone. Files come in by reference, whatever
//! `copy_images` says: a copy would be another file than the one shelved.
//!
//! Calls are done one at a time, in the order they came, so a file taken off
//! never comes back through a call from before that. Files are looked at on a
//! thread of the service's own ([`Reader`]): a drive that hangs holds that one
//! thread, never those the rest of the shell reads and saves with.

// AI agents: follow the rules for plugin code in docs/performance.md.

use std::collections::{HashMap, HashSet};
use std::hash::{DefaultHasher, Hash as _, Hasher as _};
use std::path::PathBuf;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::Duration;

use async_channel::Sender;
use gpui::{App, AsyncApp};
use mandara_services::runtime;
use mandara_services::shelf::{Landed, MAX_SHARED, Refused, Request, Server, SharedFile, SharedShelf};

use super::model::{ItemKind, StashState};
use super::{ID, Origin, entity, entity_ref, ingest, store};

/// How long files may take to be looked at for a call. Less than callers wait
/// for an answer (Files: five seconds), so they get one, and so do those who
/// ask after them.
const PATIENCE: Duration = Duration::from_secs(3);

/// What is served, and how it last looked. Dropped with the stash's other
/// state as the plugin stops, which ends the service.
pub(super) struct Shared {
    server: Server,
    /// Grows with each change of what is shared.
    revision: u64,
    /// What was shared at that revision.
    seen: u64,
    /// The Files app set when it was looked up, once a program asked for the
    /// shelves.
    looked_up: Option<String>,
    /// That app shows this shelf: the menu offers to open it there.
    pub(super) in_files: bool,
}

type Job = Box<dyn FnOnce() + Send>;

/// The thread that looks at files for calls, one at a time: there from the
/// first such call until this is dropped.
struct Reader {
    jobs: Option<Sender<Job>>,
    /// It is on a job; one given up on, when a new one is asked for.
    busy: Arc<AtomicBool>,
    patience: Duration,
}

impl Reader {
    fn new(patience: Duration) -> Self {
        Self { jobs: None, busy: Arc::default(), patience }
    }

    /// What `look` finds, or `None` when that takes too long: its find is
    /// then dropped whenever it comes, and until it does, nothing else is
    /// begun.
    async fn read<T: Send + 'static>(&mut self, look: impl FnOnce() -> T + Send + 'static) -> Option<T> {
        if self.busy.swap(true, Ordering::AcqRel) {
            return None;
        }
        let (found, answer) = async_channel::bounded(1);
        let busy = self.busy.clone();
        let job: Job = Box::new(move || {
            let result = look();
            busy.store(false, Ordering::Release);
            let _ = found.try_send(result);
        });
        if self.thread().is_none_or(|jobs| jobs.try_send(job).is_err()) {
            self.busy.store(false, Ordering::Release);
            return None;
        }
        runtime::timeout(self.patience, answer.recv()).await?.ok()
    }

    fn thread(&mut self) -> Option<&Sender<Job>> {
        if self.jobs.is_none() {
            let (jobs, waiting) = async_channel::bounded::<Job>(1);
            let started = std::thread::Builder::new().name("mandara-shelf".into()).spawn(move || {
                while let Ok(job) = waiting.recv_blocking() {
                    job();
                }
            });
            match started {
                Ok(_) => self.jobs = Some(jobs),
                Err(e) => tracing::warn!("stash: no thread to look at files: {e}"),
            }
        }
        self.jobs.as_ref()
    }
}

/// Whether two states share the same files: their shelves, which are
/// minimized, and the ids of their files. A file that moved keeps its id
/// and is counted by [`follow`]'s caller.
fn looks(state: &StashState) -> u64 {
    let mut h = DefaultHasher::new();
    for shelf in &state.shelves {
        (shelf.id, shelf.minimized).hash(&mut h);
        for item in &shelf.items {
            if matches!(item.kind, ItemKind::File { .. }) {
                item.id.hash(&mut h);
            }
        }
    }
    h.finish()
}

/// The open shelves with their files.
fn listed(state: &StashState) -> Vec<SharedShelf> {
    let files = |items: &[super::Item]| {
        items
            .iter()
            .filter_map(|i| match &i.kind {
                ItemKind::File { path, dir, .. } => Some(SharedFile { id: i.id, path: path.clone(), dir: *dir }),
                _ => None,
            })
            .collect()
    };
    state.shelves.iter().map(|s| SharedShelf { id: s.id, minimized: s.minimized, files: files(&s.items) }).collect()
}

/// Of `kinds`, those no open shelf holds yet, each once, up to
/// [`MAX_SHARED`] files in all.
fn fresh(state: &StashState, kinds: Vec<ItemKind>) -> Vec<ItemKind> {
    let mut held: HashSet<PathBuf> = state
        .shelves
        .iter()
        .flat_map(|s| &s.items)
        .filter_map(|i| path_of(&i.kind).cloned())
        .collect();
    let room = MAX_SHARED.saturating_sub(held.len());
    kinds.into_iter().filter(|k| matches!(k, ItemKind::File { path, .. } if held.insert(path.clone()))).take(room).collect()
}

/// The open shelf that holds one of `kinds`: 0 where none does.
fn holder(state: &StashState, kinds: &[ItemKind]) -> u64 {
    let paths: HashSet<&PathBuf> = kinds.iter().filter_map(path_of).collect();
    state.shelves.iter().find(|s| s.items.iter().any(|i| path_of(&i.kind).is_some_and(|path| paths.contains(path)))).map_or(0, |s| s.id)
}

fn path_of(kind: &ItemKind) -> Option<&PathBuf> {
    if let ItemKind::File { path, .. } = kind { Some(path) } else { None }
}

/// Puts every item of a file in `moved` where it is now, on closed shelves
/// too, so that a restored one still finds it. All at once: two files that
/// changed places do. Returns the items.
fn follow(state: &mut StashState, moved: &HashMap<PathBuf, (PathBuf, String)>) -> Vec<u64> {
    let mut ids = Vec::new();
    for item in state.shelves.iter_mut().chain(state.closed.iter_mut().map(|c| &mut c.shelf)).flat_map(|s| &mut s.items) {
        if let ItemKind::File { path, mime, .. } = &mut item.kind
            && let Some((to, kind)) = moved.get(path)
        {
            path.clone_from(to);
            mime.clone_from(kind);
            ids.push(item.id);
        }
    }
    ids
}

/// Serves the shelves, once they are loaded.
pub(super) fn serve(cx: &mut App) {
    let Some(e) = entity_ref(cx) else { return };
    let (calls, session) = e.update(cx, |s, _| {
        const FIRST: u64 = 1;
        let (server, calls) = Server::start(FIRST);
        s.shared = Some(Shared { server, revision: FIRST, seen: looks(&s.state), looked_up: None, in_files: false });
        (calls, s.session_id)
    });
    // Ends with the server, and the reader with it.
    cx.spawn(async move |cx| {
        let mut reader = Reader::new(PATIENCE);
        while let Ok(call) = calls.recv().await {
            take(call, &mut reader, session, cx).await;
        }
    })
    .detach();
}

/// Tells the bus when what is shared changed.
pub(super) fn tell(cx: &mut App) {
    if let Some(e) = entity_ref(cx) {
        e.update(cx, |s, _| {
            let seen = looks(&s.state);
            if let Some(shared) = s.shared.as_mut().filter(|shared| shared.seen != seen) {
                shared.seen = seen;
                shared.next();
            }
        });
    }
}

impl Shared {
    fn next(&mut self) {
        self.revision += 1;
        self.server.changed(self.revision);
    }
}

/// The revision a finished call answers with.
fn revision(cx: &App) -> Option<u64> {
    entity_ref(cx)?.read(cx).shared.as_ref().map(|s| s.revision)
}

/// Does what a call asks and answers it, before the next is taken. One Stash
/// was stopped under isn't answered: its caller is told so by the service.
async fn take(call: Request, reader: &mut Reader, session: u64, cx: &mut AsyncApp) {
    match call {
        Request::List { reply } => {
            let shelves = in_session(session, cx, |cx| Some((revision(cx)?, listed(&entity(cx).read(cx).state))));
            if let Some(shelves) = shelves {
                let _ = reply.try_send(shelves);
                cx.update(look_up_files);
            }
        }
        Request::Add { shelf, paths, reply } => {
            let read = reader.read(move || ingest::by_reference(&paths)).await;
            land(session, cx, read, &reply, |kinds, cx| add(shelf, kinds, cx));
        }
        Request::Remove { items, reply } => {
            let done = in_session(session, cx, |cx| {
                remove(&items, cx);
                revision(cx)
            });
            if let Some(revision) = done {
                let _ = reply.try_send(revision);
            }
        }
        Request::Moved { files, reply } => {
            let read = reader.read(move || ingest::moved(files)).await;
            land(session, cx, read, &reply, |moved, cx| {
                put(&moved, cx);
                Some(Ok((revision(cx)?, 0)))
            });
        }
    }
}

/// Runs `f` unless Stash was stopped since `session` began.
fn in_session<T>(session: u64, cx: &mut AsyncApp, f: impl FnOnce(&mut App) -> Option<T>) -> Option<T> {
    cx.update(|cx| if entity(cx).read(cx).session_id == session { f(cx) } else { None })
}

/// Hands what was read to `then` and answers with what that did.
fn land<T>(session: u64, cx: &mut AsyncApp, read: Option<T>, reply: &Sender<Landed>, then: impl FnOnce(T, &mut App) -> Option<Landed>) {
    let landed = match read {
        Some(found) => in_session(session, cx, |cx| then(found, cx)),
        None => {
            tracing::info!("stash: a drive doesn't answer; files on the bus were left as they are");
            Some(Err(Refused::NoAnswer))
        }
    };
    if let Some(landed) = landed {
        let _ = reply.try_send(landed);
    }
}

/// Takes `items` off whatever open shelves they are on.
fn remove(items: &HashSet<u64>, cx: &mut App) {
    let mut on: Vec<(u64, Vec<u64>)> = Vec::new();
    for shelf in listed(&entity(cx).read(cx).state) {
        let ids: Vec<u64> = shelf.files.iter().map(|f| f.id).filter(|id| items.contains(id)).collect();
        if !ids.is_empty() {
            on.push((shelf.id, ids));
        }
    }
    for (shelf, ids) in on {
        super::remove_items(shelf, &ids, cx);
    }
}

/// Adds files to `shelf`, or with 0 to the newest open one, left as it is:
/// minimized, it stays so. Where none is open, one opens at the side of the
/// screen, out of the way of the window the files came from. Answers with
/// the shelf the new ones are on; where none is new, the one that holds them
/// already.
fn add(shelf: u64, kinds: Vec<ItemKind>, cx: &mut App) -> Option<Landed> {
    let state = &entity(cx).read(cx).state;
    if shelf != 0 && state.shelf(shelf).is_none() {
        return Some(Err(Refused::NoSuchShelf));
    }
    let (latest, holder) = (state.latest(), holder(state, &kinds));
    let kinds = fresh(state, kinds);
    if kinds.is_empty() {
        return Some(Ok((revision(cx)?, holder)));
    }
    let on = if shelf != 0 { shelf } else { latest.or_else(|| super::new_shelf_aside(Origin::Asked, cx))? };
    super::add_items(on, kinds, None, cx);
    Some(Ok((revision(cx)?, on)))
}

/// Puts moved files where they are, with the icons of what they are now.
fn put(moved: &HashMap<PathBuf, (PathBuf, String)>, cx: &mut App) {
    let mut images = Vec::new();
    let ids = super::change(cx, |s, _| {
        let ids = follow(&mut s.state, moved);
        let gone: HashSet<u64> = ids.iter().copied().collect();
        s.thumbs.release_items(&gone, |i| images.push(i));
        s.icons.retain(|id, _| !gone.contains(id));
        if let Some(shared) = s.shared.as_mut().filter(|_| !gone.is_empty()) {
            shared.next();
        }
        ids
    })
    .unwrap_or_default();
    for image in images {
        cx.drop_image(image, None);
    }
    if !ids.is_empty() {
        // Thumbnails kept on disk are of the file at its old path.
        cx.background_executor().spawn({
            let ids: HashSet<u64> = ids.iter().copied().collect();
            async move { store::remove_items_thumbs(&ids) }
        })
        .detach();
        super::resolve_icons(Some(ids), cx);
    }
}

/// Once some program asked for the shelves: whether the Files app is one
/// that shows them.
fn look_up_files(cx: &mut App) {
    if entity(cx).read(cx).shared.as_ref().is_some_and(|shared| shared.looked_up.is_none()) {
        tracing::debug!("{ID}: the shelves are followed over the bus");
        look_up(cx);
    }
}

/// The settings may have changed: another Files app is looked up again.
pub(super) fn follow_files(cx: &mut App) {
    let set = crate::opener::files_app(cx);
    if entity(cx).read(cx).shared.as_ref().and_then(|shared| shared.looked_up.as_ref()).is_some_and(|looked_up| *looked_up != set) {
        look_up(cx);
    }
}

fn look_up(cx: &mut App) {
    let set = crate::opener::files_app(cx);
    let (e, session) = (entity(cx), entity(cx).read(cx).session_id);
    e.update(cx, |s, _| {
        if let Some(shared) = &mut s.shared {
            shared.looked_up = Some(set.clone());
        }
    });
    let found = crate::opener::files_has_shelf(set.clone(), cx);
    cx.spawn(async move |cx: &mut AsyncApp| {
        let found = found.await;
        in_session(session, cx, |cx| {
            entity(cx).update(cx, |s, cx| {
                // Set to another meanwhile, that one is being looked up.
                let shared = s.shared.as_mut().filter(|shared| shared.looked_up.as_ref() == Some(&set) && shared.in_files != found)?;
                shared.in_files = found;
                cx.notify();
                Some(())
            })
        });
    })
    .detach();
}

#[cfg(test)]
#[path = "bus_tests.rs"]
mod tests;
