// AI agents: follow the rules for plugin code in docs/performance.md.

use mandara_config::stash::ShelfView;

use super::super::model::{ClosedShelf, Shelf};
use super::*;

fn file(path: &str) -> ItemKind {
    ItemKind::File { path: path.into(), dir: false, mime: "text/plain".into() }
}

/// Shelves holding `kinds`, one after another; ids from 1.
fn state(shelves: Vec<Vec<ItemKind>>) -> StashState {
    let mut s = StashState::default();
    for kinds in shelves {
        let mut shelf = Shelf::new(s.take_id(), 0, None, (0.0, 0.0), (320.0, 380.0), ShelfView::Grid);
        shelf.items = kinds.into_iter().map(|kind| Item { id: s.take_id(), added: 0, moved: 0, kind }).collect();
        s.shelves.push(shelf);
    }
    s
}

fn paths(kinds: &[ItemKind]) -> Vec<&str> {
    kinds.iter().filter_map(|k| if let ItemKind::File { path, .. } = k { path.to_str() } else { None }).collect()
}

#[test]
fn only_files_are_shared_and_only_their_changes_are_told() {
    let link = ItemKind::Url { url: "https://example.org".into(), title: None, icon: None };
    let text = ItemKind::Text { blob: "t.txt".into(), preview: String::new(), chars: 0, html: None };
    let mut s = state(vec![vec![file("/a"), link.clone()], vec![text]]);
    s.shelves[1].minimized = true;
    let Listing { revision: 9, cut: false, shelves } = listed(&s, 9) else { panic!("{s:?}") };
    assert_eq!(shelves.iter().map(|s| (s.id, s.minimized, s.files.len())).collect::<Vec<_>>(), [(1, false, 1), (4, true, 0)]);
    assert_eq!(shelves[0].files[0], SharedFile { id: 2, path: "/a".into(), dir: false });

    let before = looks(&s);
    s.shelves[0].x = 200.0;
    s.shelves[0].view = ShelfView::List;
    let id = s.take_id();
    s.shelves[0].items.push(Item { id, added: 0, moved: 0, kind: link });
    assert_eq!(looks(&s), before, "nobody else shows these");
    s.shelves[0].minimized = true;
    let minimized = looks(&s);
    assert_ne!(minimized, before);
    s.shelves[0].items.remove(0);
    assert_ne!(looks(&s), minimized);
}

/// What looking at `files` found, each there as it was asked for.
fn there(files: &[&str]) -> Found<ItemKind> {
    files.iter().map(|path| (path.into(), Some(Some(file(path))))).collect()
}

fn asked(files: &[&str]) -> Vec<PathBuf> {
    files.iter().map(PathBuf::from).collect()
}

/// Each file has an answer of its own, and none is on the shelves twice.
#[test]
fn each_file_to_add_is_answered() {
    let s = state(vec![vec![file("/a")], vec![file("/b")]]);
    let names = asked(&["/b", "/c", "/gone", "/x/../a", "/c", "/hangs", "/d"]);
    assert_eq!(unshelved(&s, &names), asked(&["/c", "/gone", "/x/../a", "/hangs", "/d"]), "one on a shelf isn't looked at");
    let mut found = there(&["/c", "/d"]);
    found.insert("/gone".into(), Some(None));
    found.insert("/hangs".into(), None);
    found.insert("/x/../a".into(), Some(Some(file("/a"))));
    let (kinds, places) = sorted(&s, &names, found);
    assert_eq!(paths(&kinds), ["/c", "/d"]);
    let told: Vec<(&str, u64, u64)> = landed(&places, 3, &[50, 51]).iter().map(|l| (l.outcome.name(), l.shelf, l.item)).collect();
    assert_eq!(told, [("held", 3, 4), ("added", 3, 50), ("missing", 0, 0), ("held", 1, 2), ("held", 3, 50), ("unreachable", 0, 0), ("added", 3, 51)]);
    // Its shelf closed meanwhile: they can be asked again.
    assert_eq!(landed(&places, 3, &[])[1], Outcome::Unreachable.into());
}

/// The user may drop more than is shared, and a file twice.
#[test]
fn past_the_shared_files_the_list_says_so_and_nothing_is_added() {
    let dropped = |n: usize| (0..n).map(|_| file("/twice")).collect::<Vec<_>>();
    let counts = |s: &StashState| {
        let listing = listed(s, 1);
        (listing.cut, listing.shelves.iter().map(|s| s.files.len()).collect::<Vec<_>>())
    };
    let added = |s: &StashState, files: &[&str]| {
        let (kinds, places) = sorted(s, &asked(files), there(files));
        (kinds.len(), places)
    };
    let full = Place::Not(Outcome::Full);
    let s = state(vec![dropped(MAX_SHARED - 1), dropped(3), dropped(2)]);
    assert_eq!(counts(&s), (true, vec![MAX_SHARED - 1, 1, 0]));
    assert_eq!(added(&s, &["/x"]), (0, vec![full]));
    let s = state(vec![dropped(MAX_SHARED - 1)]);
    assert_eq!(counts(&s), (false, vec![MAX_SHARED - 1]));
    assert_eq!(added(&s, &["/x", "/twice", "/y"]), (1, vec![Place::New(0), Place::On(1, 2), full]), "each counts, as listed");
    let s = state(vec![dropped(MAX_SHARED), Vec::new()]);
    assert_eq!(counts(&s), (false, vec![MAX_SHARED, 0]), "all of them fit");
}

/// Of files that moved, one that can't be followed is answered so and holds
/// back only those that take its name.
#[test]
fn each_moved_file_is_answered() {
    let mut s = state(vec![vec![file("/a"), file("/b"), file("/c"), file("/d"), file("/1"), file("/2")], vec![file("/closed")]]);
    let closed = s.shelves.remove(1);
    s.closed.push(ClosedShelf { shelf: closed, closed: 1 });
    let files: Vec<(PathBuf, Option<PathBuf>)> = [
        ("/a", Some("/z")),
        ("/b", Some("/hangs")),
        ("/c", Some("/gone")),
        ("/d", None),
        ("/nobody", Some("/y")),
        ("/closed", Some("/back")),
        // Two that changed places, and a third that takes the name of one
        // that can't be followed.
        ("/1", Some("/2")),
        ("/2", Some("/1")),
    ]
    .into_iter()
    .map(|(from, to)| (from.into(), to.map(PathBuf::from)))
    .collect();
    let (from, to) = sought(&s, &files);
    assert_eq!(from, asked(&["/a", "/b", "/c", "/closed", "/1", "/2"]));
    assert_eq!(to, asked(&["/z", "/hangs", "/gone", "/back", "/2", "/1"]));
    let found = |missing: &[&str], hangs: &[&str]| -> Found<(PathBuf, String)> {
        let find = |to: &PathBuf| match to.to_str().unwrap() {
            to if hangs.contains(&to) => None,
            to if missing.contains(&to) => Some(None),
            to => Some(Some((to.into(), "text/plain".to_string()))),
        };
        from.iter().cloned().zip(to.iter().map(find)).collect()
    };
    let names = |outcomes: &[Outcome]| outcomes.iter().map(|o| o.name()).collect::<Vec<_>>();
    let (outcomes, moved) = follows(&s, &files, found(&["/gone"], &["/hangs"]));
    assert_eq!(names(&outcomes), ["moved", "unreachable", "missing", "invalid", "unheld", "moved", "moved", "moved"]);
    assert_eq!(moved.len(), 4);
    let (outcomes, moved) = follows(&s, &files, found(&["/gone"], &["/hangs", "/1"]));
    assert_eq!(names(&outcomes)[6..], ["unreachable", "unreachable"], "or both would be the same file");
    assert_eq!(moved.len(), 2);
}

#[test]
fn moved_files_are_followed_at_once_on_closed_shelves_too() {
    let mut s = state(vec![vec![file("/a"), file("/b"), file("/c")], vec![file("/a")]]);
    let closed = s.shelves.remove(1);
    s.closed.push(ClosedShelf { shelf: closed, closed: 1 });
    let to = |path: &str| (PathBuf::from(path), "image/png".to_string());
    // Two that changed places.
    let ids = follow(&mut s, &HashMap::from([("/a".into(), to("/b")), ("/b".into(), to("/a"))]));
    assert_eq!(ids, [2, 3, 6]);
    let kinds = |items: &[Item]| items.iter().map(|i| i.kind.clone()).collect::<Vec<_>>();
    assert_eq!(paths(&kinds(&s.shelves[0].items)), ["/b", "/a", "/c"]);
    assert_eq!(paths(&kinds(&s.closed[0].shelf.items)), ["/b"]);
    assert_eq!(s.shelves[0].items.iter().map(|i| i.moved).collect::<Vec<_>>(), [1, 1, 0]);
    assert!(matches!(&s.shelves[0].items[0].kind, ItemKind::File { mime, .. } if mime == "image/png"));
    assert!(follow(&mut s, &HashMap::from([("/nowhere".into(), to("/x"))])).is_empty());
}

/// One way to write each file, which the calls that name it take.
#[test]
fn files_are_shelved_by_their_plain_path() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path().canonicalize().unwrap();
    std::fs::create_dir_all(root.join("far/deep")).unwrap();
    std::fs::create_dir(root.join("near")).unwrap();
    std::fs::write(root.join("far/report.txt"), b"x").unwrap();
    std::os::unix::fs::symlink(root.join("far/deep"), root.join("near/link")).unwrap();
    std::os::unix::fs::symlink(root.join("far/report.txt"), root.join("near/alias")).unwrap();
    let shelved = |path: &str| ingest::by_reference(&[], &root.join(path)).iter().filter_map(path_of).cloned().collect::<Vec<_>>();
    assert_eq!(shelved("near/../far/report.txt"), [root.join("far/report.txt")]);
    assert_eq!(shelved("far/.//deep/"), [root.join("far/deep")]);
    assert_eq!(shelved("near/link/../report.txt"), [root.join("far/report.txt")], "out of the folder the link leads to");
    assert_eq!(shelved("near/alias"), [root.join("near/alias")], "a link stays what was shelved");
    assert_eq!(ingest::plain(std::path::Path::new("/nowhere/at/../all")), PathBuf::from("/nowhere/all"));
}

#[test]
fn what_is_read_for_a_call_is_only_what_is_there() {
    let dir = tempfile::tempdir().unwrap();
    let (here, gone, pipe) = (dir.path().join("it's 100% قائمة.png"), dir.path().join("gone"), dir.path().join("pipe"));
    std::fs::write(&here, b"not a picture").unwrap();
    assert!(std::process::Command::new("mkfifo").arg(&pipe).status().unwrap().success());
    assert!(matches!(ingest::by_reference(&[], &here), Some(ItemKind::File { path, dir: false, .. }) if path == here));
    assert!(matches!(ingest::by_reference(&[], dir.path()), Some(ItemKind::File { dir: true, .. })));
    assert!(ingest::by_reference(&[], &gone).is_none());
    assert!(ingest::by_reference(&[], &pipe).is_some(), "without waiting for who writes to it");
    assert_eq!(ingest::moved(&[], &here).unwrap().0, here);
    assert!(ingest::moved(&[], &gone).is_none());
}
