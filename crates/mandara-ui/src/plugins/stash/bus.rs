//! The shelves shared with the Files app: while Stash runs, their files are
//! served as `org.mandara.Shelf1` ([`mandara_services::shelf`]), so a file
//! manager with a shelf of its own shows the same files, and what it adds,
//! takes off or renames is so here too.
//!
//! Every change of a shelf goes through [`super::change`], which asks here
//! whether what is shared changed ([`tell`]): moving, resizing or restyling
//! a shelf says nothing to anyone. Files come in by reference, whatever
//! `copy_images` says: a copy would be another file than the one shelved.

// AI agents: follow the rules for plugin code in docs/performance.md.

use std::collections::{HashMap, HashSet};
use std::hash::{DefaultHasher, Hash as _, Hasher as _};
use std::path::PathBuf;

use gpui::{App, AsyncApp};
use mandara_services::shelf::{MAX_SHARED, Refused, Request, Server, SharedFile, SharedShelf};

use super::model::{ItemKind, StashState};
use super::{ID, Origin, entity, entity_ref, ingest, store};

/// What is served, and how it last looked. Dropped with the stash's other
/// state as the plugin stops, which ends the service.
pub(super) struct Shared {
    server: Server,
    /// Grows with each change of what is shared.
    revision: u64,
    /// What was shared at that revision.
    seen: u64,
    /// The Files app was looked up, once a program asked for the shelves.
    looked_up: bool,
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
        .filter_map(|i| if let ItemKind::File { path, .. } = &i.kind { Some(path.clone()) } else { None })
        .collect();
    let room = MAX_SHARED.saturating_sub(held.len());
    kinds.into_iter().filter(|k| matches!(k, ItemKind::File { path, .. } if held.insert(path.clone()))).take(room).collect()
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
    let calls = e.update(cx, |s, _| {
        const FIRST: u64 = 1;
        let (server, calls) = Server::start(FIRST);
        s.shared = Some(Shared { server, revision: FIRST, seen: looks(&s.state), looked_up: false, in_files: false });
        calls
    });
    // Ends with the server.
    cx.spawn(async move |cx| {
        while let Ok(call) = calls.recv().await {
            cx.update(|cx| take(call, cx));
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

/// Does what a call asks and answers it. What reads files does so off the
/// UI thread, and holds no other call meanwhile.
fn take(call: Request, cx: &mut App) {
    match call {
        Request::List { reply } => {
            if let Some(revision) = revision(cx) {
                let _ = reply.try_send((revision, listed(&entity(cx).read(cx).state)));
                look_up_files(cx);
            }
        }
        Request::Add { shelf, paths, reply } => {
            let read = cx.background_executor().spawn(async move { ingest::by_reference(&paths) });
            land(cx, read, move |kinds, cx| {
                let _ = reply.try_send(add(shelf, kinds, cx)?);
                Some(())
            });
        }
        Request::Remove { items, reply } => {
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
            if let Some(revision) = revision(cx) {
                let _ = reply.try_send(revision);
            }
        }
        Request::Moved { files, reply } => {
            let read = cx.background_executor().spawn(async move { ingest::moved(files) });
            land(cx, read, move |moved, cx| {
                put(&moved, cx);
                let _ = reply.try_send(revision(cx)?);
                Some(())
            });
        }
    }
}

/// Hands what `read` found to `then`, unless Stash was stopped meanwhile.
fn land<T: 'static>(cx: &mut App, read: gpui::Task<T>, then: impl FnOnce(T, &mut App) -> Option<()> + 'static) {
    let session = entity(cx).read(cx).session_id;
    cx.spawn(async move |cx: &mut AsyncApp| {
        let found = read.await;
        cx.update(|cx| {
            if entity(cx).read(cx).session_id == session {
                then(found, cx);
            }
        });
    })
    .detach();
}

/// Adds files to `shelf`, or with 0 to the newest open one, left as it is:
/// minimized, it stays so. Where none is open, one opens at the side of the
/// screen, out of the way of the window the files came from.
fn add(shelf: u64, kinds: Vec<ItemKind>, cx: &mut App) -> Option<Result<(u64, u64), Refused>> {
    let state = &entity(cx).read(cx).state;
    if shelf != 0 && state.shelf(shelf).is_none() {
        return Some(Err(Refused::NoSuchShelf));
    }
    let latest = state.latest();
    let kinds = fresh(state, kinds);
    let mut on = if shelf == 0 { latest } else { Some(shelf) };
    if !kinds.is_empty() {
        if on.is_none() {
            on = super::new_shelf_aside(Origin::Asked, cx);
        }
        super::add_items(on?, kinds, None, cx);
    }
    Some(Ok((revision(cx)?, on.unwrap_or(0))))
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
    let first = entity(cx).update(cx, |s, _| s.shared.as_mut().is_some_and(|shared| !std::mem::replace(&mut shared.looked_up, true)));
    if !first {
        return;
    }
    let found = crate::opener::files_has_shelf(cx);
    land(cx, found, |found, cx| {
        entity(cx).update(cx, |s, cx| {
            if let Some(shared) = s.shared.as_mut().filter(|_| found) {
                shared.in_files = true;
                cx.notify();
            }
        });
        Some(())
    });
    tracing::debug!("{ID}: the shelves are followed over the bus");
}

#[cfg(test)]
#[path = "bus_tests.rs"]
mod tests;
