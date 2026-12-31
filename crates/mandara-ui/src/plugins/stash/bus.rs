//! The shelves shared with the Files app: while Stash runs, their files are
//! served as `sh.mandara.Shelf1` ([`mandara_services::shelf`]), so a file
//! manager with a shelf of its own shows the same files, and what it adds,
//! takes off or renames is so here too.
//!
//! Every change of a shelf goes through [`super::change`], which asks here
//! whether what is shared changed ([`tell`]): moving, resizing or restyling
//! a shelf says nothing to anyone. Files come in by reference, whatever
//! `copy_images` says: a copy would be another file than the one shelved.
//!
//! Calls are done one at a time, in the order they came, so a file taken off
//! never comes back through a call from before that. Files are looked at on
//! threads of the service's own ([`super::reach`]), each file apart: one on a
//! drive that hangs is answered as unreachable and holds back no other, nor
//! the rest of the shell.

// AI agents: follow the rules for plugin code in docs/performance.md.

use std::collections::{HashMap, HashSet};
use std::hash::{DefaultHasher, Hash as _, Hasher as _};
use std::path::{Path, PathBuf};
use std::sync::OnceLock;
use std::time::Duration;

use gpui::{App, AsyncApp, Task};
use mandara_services::shelf::{Done, Landed, Listing, MAX_SHARED, NoSuchShelf, Outcome, Request, Server, SharedFile, SharedShelf};

use super::model::{ItemKind, StashState};
use super::reach::{Patience, Reach};
use super::{ID, Item, Origin, entity, entity_ref, ingest, store};

/// How long files may take to be looked at: for a call less than callers wait
/// for an answer (Files: five seconds), so that one with files on drives that
/// hang gets one.
const PATIENCE: Patience = Patience { file: Duration::from_secs(1), call: Duration::from_secs(3) };

/// What is served, and how it last looked. Dropped with the stash's other
/// state as the plugin stops, which ends the service.
pub(super) struct Shared {
    server: Server,
    /// Grows with each change of what is shared.
    revision: u64,
    /// What was shared at that revision.
    seen: u64,
    /// Looks up `in_files`, first when a program asks for the shelves; ends
    /// as it is replaced.
    looking: Option<Task<()>>,
    /// That app shows this shelf: the menu offers to open it there.
    pub(super) in_files: bool,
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

/// The open shelves with their files, up to [`MAX_SHARED`] in all: the user
/// may have dropped more.
fn listed(state: &StashState, revision: u64) -> Listing {
    let mut room = MAX_SHARED;
    let mut cut = false;
    let mut files = |items: &[Item]| {
        let mut all = items.iter().filter_map(|i| match &i.kind {
            ItemKind::File { path, dir, .. } => Some((i.id, path, *dir)),
            _ => None,
        });
        let files: Vec<SharedFile> = all.by_ref().take(room).map(|(id, path, dir)| SharedFile { id, path: path.clone(), dir }).collect();
        cut |= all.next().is_some();
        room -= files.len();
        files
    };
    let shelves = state.shelves.iter().map(|s| SharedShelf { id: s.id, minimized: s.minimized, files: files(&s.items) }).collect();
    Listing { revision, cut, shelves }
}

fn path_of(kind: &ItemKind) -> Option<&PathBuf> {
    if let ItemKind::File { path, .. } = kind { Some(path) } else { None }
}

/// What looking at files found, by the path each was asked by: of one on a
/// drive that doesn't answer `None`, of one that isn't there `Some(None)`.
type Found<T> = HashMap<PathBuf, Option<Option<T>>>;

/// Where a file to add is.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Place {
    /// On this shelf, as this item.
    On(u64, u64),
    /// This one of those to be added now.
    New(usize),
    Not(Outcome),
}

/// The files on the open shelves, each with its (first) shelf and item.
fn holders(state: &StashState) -> HashMap<&Path, Place> {
    let mut holders = HashMap::new();
    for shelf in &state.shelves {
        for item in &shelf.items {
            if let Some(path) = path_of(&item.kind) {
                holders.entry(path.as_path()).or_insert(Place::On(shelf.id, item.id));
            }
        }
    }
    holders
}

/// Of `paths`, those no open shelf holds, each once.
fn unshelved(state: &StashState, paths: &[PathBuf]) -> Vec<PathBuf> {
    let held = holders(state);
    let mut seen = HashSet::new();
    paths.iter().filter(|path| !held.contains_key(path.as_path()) && seen.insert(*path)).cloned().collect()
}

/// Which of the files found are to be put on a shelf, and where each of
/// `paths` is then. No file is on the shelves twice for this, nor more than
/// [`MAX_SHARED`] in all.
fn sorted(state: &StashState, paths: &[PathBuf], mut found: Found<ItemKind>) -> (Vec<ItemKind>, Vec<Place>) {
    // The user may have dropped a file twice: each counts, as listed.
    let files = state.shelves.iter().flat_map(|s| &s.items).filter(|i| path_of(&i.kind).is_some()).count();
    let room = MAX_SHARED.saturating_sub(files);
    let mut held: HashMap<PathBuf, Place> = holders(state).into_iter().map(|(path, place)| (path.to_path_buf(), place)).collect();
    let mut kinds: Vec<ItemKind> = Vec::new();
    let mut place = |path: &PathBuf| {
        if let Some(place) = held.get(path) {
            return *place;
        }
        let place = match found.remove(path) {
            // One taken off since it was asked for wasn't looked at.
            None | Some(None) => Place::Not(Outcome::Unreachable),
            Some(Some(None)) => Place::Not(Outcome::Missing),
            Some(Some(Some(kind))) => match path_of(&kind).and_then(|plain| held.get(plain)) {
                Some(place) => *place,
                None if kinds.len() >= room => Place::Not(Outcome::Full),
                None => {
                    let new = Place::New(kinds.len());
                    held.extend(path_of(&kind).map(|plain| (plain.clone(), new)));
                    kinds.push(kind);
                    new
                }
            },
        };
        held.insert(path.clone(), place);
        place
    };
    let places = paths.iter().map(&mut place).collect();
    (kinds, places)
}

/// What became of each file to add, those that were new being `ids` on
/// `shelf` now: named twice, one is added once.
fn landed(places: &[Place], shelf: u64, ids: &[u64]) -> Vec<Landed> {
    let mut answered = HashSet::new();
    let land = |place: &Place| match *place {
        Place::On(shelf, item) => Landed { outcome: Outcome::Held, shelf, item },
        Place::New(n) => match ids.get(n) {
            Some(&item) => Landed { outcome: if answered.insert(n) { Outcome::Added } else { Outcome::Held }, shelf, item },
            None => Outcome::Unreachable.into(),
        },
        Place::Not(outcome) => outcome.into(),
    };
    places.iter().map(land).collect()
}

/// Every item, on closed shelves too.
fn all_items(state: &StashState) -> impl Iterator<Item = &Item> {
    state.shelves.iter().chain(state.closed.iter().map(|c| &c.shelf)).flat_map(|s| &s.items)
}

/// Where files that moved are to be looked for: of `files`, those a shelf
/// has, by where they were.
fn sought(state: &StashState, files: &[(PathBuf, Option<PathBuf>)]) -> (Vec<PathBuf>, Vec<PathBuf>) {
    let held: HashSet<&PathBuf> = all_items(state).filter_map(|i| path_of(&i.kind)).collect();
    files.iter().filter(|(from, _)| held.contains(from)).filter_map(|(from, to)| Some((from.clone(), to.clone()?))).unzip()
}

/// What becomes of each of `files`, and which are to be followed, to where.
///
/// Files whose new names are others' old ones (two that changed places, a
/// numbered row that moved up) go together: where one of them can't, neither
/// can one that takes its name, or two would be the same file.
fn follows(state: &StashState, files: &[(PathBuf, Option<PathBuf>)], mut found: Found<(PathBuf, String)>) -> (Vec<Outcome>, HashMap<PathBuf, (PathBuf, String)>) {
    let held: HashSet<&PathBuf> = all_items(state).filter_map(|i| path_of(&i.kind)).collect();
    let mut follows = HashMap::new();
    let mut outcomes: Vec<Outcome> = files
        .iter()
        .map(|(from, to)| {
            if to.is_none() {
                return Outcome::Invalid;
            }
            if !held.contains(from) {
                return Outcome::Unheld;
            }
            match found.remove(from) {
                None | Some(None) => Outcome::Unreachable,
                Some(Some(None)) => Outcome::Missing,
                Some(Some(Some(there))) => {
                    follows.insert(from.clone(), there);
                    Outcome::Moved
                }
            }
        })
        .collect();
    let mut stay: Vec<usize> = (0..files.len()).filter(|&n| outcomes[n] != Outcome::Moved && held.contains(&files[n].0)).collect();
    if !stay.is_empty() {
        let mut onto: HashMap<PathBuf, Vec<usize>> = HashMap::new();
        for (n, (from, _)) in files.iter().enumerate() {
            if let Some((to, _)) = follows.get(from) {
                onto.entry(to.clone()).or_default().push(n);
            }
        }
        while let Some(stays) = stay.pop() {
            for n in onto.remove(&files[stays].0).unwrap_or_default() {
                outcomes[n] = outcomes[stays];
                follows.remove(&files[n].0);
                stay.push(n);
            }
        }
    }
    (outcomes, follows)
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
            item.moved += 1;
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
        s.shared = Some(Shared { server, revision: FIRST, seen: looks(&s.state), looking: None, in_files: false });
        (calls, s.session_id)
    });
    // Ends with the server.
    cx.spawn(async move |cx| {
        let mut reach = Reach::new(PATIENCE);
        while let Ok(call) = calls.recv().await {
            take(call, &mut reach, session, cx).await;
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
async fn take(call: Request, reach: &mut Reach, session: u64, cx: &mut AsyncApp) {
    match call {
        Request::List { reply } => {
            let listing = in_session(session, cx, |cx| Some(listed(&entity(cx).read(cx).state, revision(cx)?)));
            if let Some(listing) = listing {
                let _ = reply.try_send(listing);
                cx.update(followed);
            }
        }
        Request::Add { shelf, paths, reply } => {
            let Some(new) = in_session(session, cx, |cx| {
                let state = &entity(cx).read(cx).state;
                Some(is_open(state, shelf).then(|| unshelved(state, &paths)))
            }) else {
                return;
            };
            let done = match new {
                Some(new) => {
                    let found = look(reach, cx, new.clone(), new, ingest::by_reference).await;
                    in_session(session, cx, |cx| add(shelf, &paths, found, cx))
                }
                None => Some(Err(NoSuchShelf)),
            };
            if let Some(done) = done {
                let _ = reply.try_send(done);
            }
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
            let Some((from, to)) = in_session(session, cx, |cx| Some(sought(&entity(cx).read(cx).state, &files))) else { return };
            let found = look(reach, cx, from, to, ingest::moved).await;
            let done = in_session(session, cx, |cx| {
                let (outcomes, moved) = follows(&entity(cx).read(cx).state, &files, found);
                put(&moved, cx);
                Some((revision(cx)?, outcomes))
            });
            if let Some(done) = done {
                let _ = reply.try_send(done);
            }
        }
    }
}

/// What `look` finds at each of `paths`, by its `names`, with nothing of it
/// on the UI thread.
async fn look<T: Send + 'static>(reach: &mut Reach, cx: &AsyncApp, names: Vec<PathBuf>, paths: Vec<PathBuf>, look: fn(&[PathBuf], &Path) -> Option<T>) -> Found<T> {
    if paths.is_empty() {
        return Found::new();
    }
    let mut lent = reach.lend();
    let (back, found) = cx
        .background_executor()
        .spawn(async move {
            let dirs = OnceLock::new();
            let found = lent.look(paths, move |path| look(dirs.get_or_init(ingest::mime_dirs), path)).await;
            (lent, names.into_iter().zip(found).collect::<Found<T>>())
        })
        .await;
    *reach = back;
    let late = found.values().filter(|f| f.is_none()).count();
    if late > 0 {
        tracing::info!("stash: {late} files on the bus are on a drive that doesn't answer; left as they are");
    }
    found
}

/// Runs `f` unless Stash was stopped since `session` began.
fn in_session<T>(session: u64, cx: &mut AsyncApp, f: impl FnOnce(&mut App) -> Option<T>) -> Option<T> {
    cx.update(|cx| if entity(cx).read(cx).session_id == session { f(cx) } else { None })
}

/// Takes `items` off whatever open shelves they are on.
fn remove(items: &HashSet<u64>, cx: &mut App) {
    let mut on: Vec<(u64, Vec<u64>)> = Vec::new();
    for shelf in &entity(cx).read(cx).state.shelves {
        let ids: Vec<u64> = shelf.items.iter().filter(|i| path_of(&i.kind).is_some() && items.contains(&i.id)).map(|i| i.id).collect();
        if !ids.is_empty() {
            on.push((shelf.id, ids));
        }
    }
    for (shelf, ids) in on {
        super::remove_items(shelf, &ids, cx);
    }
}

/// Whether `shelf` can be added to: an open one, or 0.
fn is_open(state: &StashState, shelf: u64) -> bool {
    shelf == 0 || state.shelf(shelf).is_some()
}

/// Adds the files found at `paths` to `shelf`, or with 0 to the newest open
/// one, left as it is: minimized, it stays so. Where none is open, one opens
/// at the side of the screen, out of the way of the window the files came
/// from; not for none.
fn add(shelf: u64, paths: &[PathBuf], found: Found<ItemKind>, cx: &mut App) -> Option<Result<Done<Landed>, NoSuchShelf>> {
    let state = &entity(cx).read(cx).state;
    if !is_open(state, shelf) {
        return Some(Err(NoSuchShelf));
    }
    let latest = state.latest();
    let (kinds, places) = sorted(state, paths, found);
    let (on, ids) = if kinds.is_empty() {
        (0, Vec::new())
    } else {
        let on = if shelf != 0 { shelf } else { latest.or_else(|| super::new_shelf_aside(Origin::Asked, cx))? };
        (on, super::add_items(on, kinds, None, cx))
    };
    Some(Ok((revision(cx)?, landed(&places, on, &ids))))
}

/// Puts moved files where they are, with the icons of what they are now.
fn put(moved: &HashMap<PathBuf, (PathBuf, String)>, cx: &mut App) {
    if moved.is_empty() {
        return;
    }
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

/// A program asked for the shelves: from the first time on, whether the Files
/// app is one that shows them is of interest.
fn followed(cx: &mut App) {
    if entity(cx).read(cx).shared.as_ref().is_some_and(|shared| shared.looking.is_none()) {
        tracing::debug!("{ID}: the shelves are followed over the bus");
        look_up(cx);
    }
}

/// A shelf's menu was opened: another app may open folders by now.
pub(super) fn menu_opened(cx: &mut App) {
    if entity(cx).read(cx).shared.as_ref().is_some_and(|shared| shared.looking.is_some()) {
        look_up(cx);
    }
}

fn look_up(cx: &mut App) {
    let found = crate::opener::files_has_shelf(cx);
    let looking = cx.spawn(async move |cx: &mut AsyncApp| {
        let found = found.await;
        cx.update(|cx| {
            entity(cx).update(cx, |s, cx| {
                if let Some(shared) = s.shared.as_mut().filter(|shared| shared.in_files != found) {
                    shared.in_files = found;
                    cx.notify();
                }
            });
        });
    });
    entity(cx).update(cx, |s, _| {
        if let Some(shared) = &mut s.shared {
            shared.looking = Some(looking);
        }
    });
}

#[cfg(test)]
#[path = "bus_tests.rs"]
mod tests;
