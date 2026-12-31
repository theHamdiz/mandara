// AI agents: follow the rules for plugin code in docs/performance.md.

use mandara_config::stash::ShelfView;

use super::super::model::{ClosedShelf, Item, Shelf};
use super::*;

fn file(path: &str) -> ItemKind {
    ItemKind::File { path: path.into(), dir: false, mime: "text/plain".into() }
}

/// Shelves holding `kinds`, one after another; ids from 1.
fn state(shelves: Vec<Vec<ItemKind>>) -> StashState {
    let mut s = StashState::default();
    for kinds in shelves {
        let mut shelf = Shelf::new(s.take_id(), 0, None, (0.0, 0.0), (320.0, 380.0), ShelfView::Grid);
        shelf.items = kinds.into_iter().map(|kind| Item { id: s.take_id(), added: 0, kind }).collect();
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
    let shelves = listed(&s);
    assert_eq!(shelves.iter().map(|s| (s.id, s.minimized, s.files.len())).collect::<Vec<_>>(), [(1, false, 1), (4, true, 0)]);
    assert_eq!(shelves[0].files[0], SharedFile { id: 2, path: "/a".into(), dir: false });

    let before = looks(&s);
    s.shelves[0].x = 200.0;
    s.shelves[0].view = ShelfView::List;
    let id = s.take_id();
    s.shelves[0].items.push(Item { id, added: 0, kind: link });
    assert_eq!(looks(&s), before, "nobody else shows these");
    s.shelves[0].minimized = true;
    let minimized = looks(&s);
    assert_ne!(minimized, before);
    s.shelves[0].items.remove(0);
    assert_ne!(looks(&s), minimized);
}

#[test]
fn a_file_is_taken_once_whatever_shelf_it_is_on() {
    let s = state(vec![vec![file("/a")], vec![file("/b")]]);
    let taken = fresh(&s, vec![file("/b"), file("/c"), file("/a"), file("/c"), file("/d")]);
    assert_eq!(paths(&taken), ["/c", "/d"]);
    // Up to what is shared in all.
    let full = state(vec![(0..MAX_SHARED - 1).map(|n| file(&format!("/f/{n}"))).collect()]);
    assert_eq!(paths(&fresh(&full, vec![file("/f/1"), file("/x"), file("/y")])), ["/x"]);
}

#[test]
fn files_already_shelved_are_answered_with_their_shelf() {
    let s = state(vec![vec![file("/a")], vec![file("/b")]]);
    let on = s.shelves[1].id;
    assert_eq!(holder(&s, &[file("/c"), file("/b")]), on);
    assert_eq!(holder(&s, &[file("/c")]), 0);
    assert_eq!(holder(&s, &[]), 0);
}

/// A drive that hangs holds one thread, whatever is asked meanwhile, and
/// what it finds after all is dropped.
#[test]
fn a_look_that_hangs_is_given_up_and_nothing_else_begun() {
    const PATIENCE: Duration = Duration::from_secs(20);
    let mut reader = Reader::new(Duration::from_millis(50));
    let begun = Arc::new(std::sync::atomic::AtomicUsize::new(0));
    let look = |on: async_channel::Receiver<()>| {
        let begun = begun.clone();
        move || {
            begun.fetch_add(1, Ordering::AcqRel);
            let _ = on.recv_blocking();
            std::thread::current().id()
        }
    };
    let (drive, hangs) = async_channel::bounded::<()>(1);
    runtime::block_on(async {
        assert!(reader.read(look(hangs.clone())).await.is_none());
        let asked = std::time::Instant::now();
        for _ in 0..100 {
            assert!(reader.read(look(hangs.clone())).await.is_none());
        }
        assert!(asked.elapsed() < reader.patience * 100, "they don't wait for it");
        assert_eq!(begun.load(Ordering::Acquire), 1);

        // The drive is back.
        drop(drive);
        reader.patience = PATIENCE;
        let asked = std::time::Instant::now();
        while reader.busy.load(Ordering::Acquire) {
            assert!(asked.elapsed() < PATIENCE, "it ends");
            runtime::sleep(Duration::from_millis(5)).await;
        }
        let on = reader.read(look(hangs.clone())).await.unwrap();
        assert_eq!(reader.read(look(hangs)).await, Some(on), "one thread for all");
    });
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
    assert!(matches!(&s.shelves[0].items[0].kind, ItemKind::File { mime, .. } if mime == "image/png"));
    assert!(follow(&mut s, &HashMap::from([("/nowhere".into(), to("/x"))])).is_empty());
}

#[test]
fn what_is_read_for_a_call_is_only_what_is_there() {
    let dir = tempfile::tempdir().unwrap();
    let (here, gone) = (dir.path().join("it's 100% قائمة.png"), dir.path().join("gone"));
    std::fs::write(&here, b"not a picture").unwrap();
    let kinds = ingest::by_reference(&[gone.clone(), here.clone(), dir.path().to_path_buf()]);
    assert!(matches!(&kinds[..], [ItemKind::File { path, dir: false, .. }, ItemKind::File { dir: true, .. }] if *path == here), "{kinds:?}");
    let moved = ingest::moved(HashMap::from([("/a".into(), here.clone()), ("/b".into(), gone)]));
    assert_eq!(moved.len(), 1);
    assert_eq!(moved[std::path::Path::new("/a")].0, here);
}
