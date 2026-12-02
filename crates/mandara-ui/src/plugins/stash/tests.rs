use super::*;

#[test]
fn file_type_icons_go_from_specific_to_generic() {
    assert_eq!(icon_names(true, "inode/directory"), ["folder", "inode-directory"]);
    assert_eq!(icon_names(false, "image/png"), ["image-png", "image-x-generic", "application-x-generic", "text-x-generic"]);
    assert_eq!(icon_names(false, "application/pdf"), ["application-pdf", "application-x-generic", "text-x-generic"]);
}

#[test]
fn minimized_shelves_go_where_the_setting_says() {
    assert_eq!(minimize_targets(MinimizeTo::Bar), (true, false));
    assert_eq!(minimize_targets(MinimizeTo::Tray), (false, true));
    assert_eq!(minimize_targets(MinimizeTo::Both), (true, true));
}

#[test]
fn listing_reports_shelves_items_and_closed_ones() {
    let mut s = StashState::default();
    let id = s.take_id();
    let mut shelf = Shelf::new(id, 0, Some("DP-1".into()), (1.0, 2.0), (320.0, 380.0), ShelfView::List);
    let item = s.take_id();
    shelf.items.push(Item { id: item, added: 0, kind: ItemKind::Url { url: "https://example.org/a".into(), title: Some("A page".into()), icon: None } });
    s.shelves.push(shelf);
    let closed = s.take_id();
    let mut c = Shelf::new(closed, 0, None, (0.0, 0.0), (320.0, 380.0), ShelfView::Grid);
    let other = s.take_id();
    c.items.push(Item { id: other, added: 0, kind: ItemKind::Text { blob: "t.txt".into(), preview: "hello".into(), chars: 5, html: None } });
    s.shelves.push(c);
    s.close(closed, false, 42);
    let j = list_json(&s);
    assert_eq!(j["shelves"][0]["view"], "list");
    assert_eq!(j["shelves"][0]["items"][0]["kind"], "url");
    assert_eq!(j["shelves"][0]["items"][0]["title"], "A page");
    assert_eq!(j["closed"][0]["id"], closed);
    assert_eq!(j["closed"][0]["items"], 1);
}

#[test]
fn staged_restore_prevents_duplicates_handles_cancel_and_partial_failures() {
    let dir = tempfile::tempdir().unwrap();
    let mut s = StashState::default();
    let primary = s.take_id();
    let closed_a = s.take_id();
    let closed_b = s.take_id();

    let item_ok = s.take_id();
    let item_bad = s.take_id();
    let item_b = s.take_id();

    s.shelves.push(Shelf::new(primary, 1, None, (0.0, 0.0), (320.0, 380.0), ShelfView::List));

    let from_a = dir.path().join(closed_a.to_string());
    let to_dir = dir.path().join(primary.to_string());
    let blob_ok = store::write_blob(&from_a, "good", "txt", b"hello").unwrap();

    let mut sh_a = Shelf::new(closed_a, 1, None, (0.0, 0.0), (320.0, 380.0), ShelfView::List);
    sh_a.items.push(Item { id: item_ok, added: 1, kind: ItemKind::Text { blob: blob_ok, preview: "hello".into(), chars: 5, html: None } });
    sh_a.items.push(Item { id: item_bad, added: 2, kind: ItemKind::Text { blob: "missing.txt".into(), preview: "bad".into(), chars: 3, html: None } });
    s.shelves.push(sh_a);
    s.close(closed_a, false, 10);

    let mut sh_b = Shelf::new(closed_b, 2, None, (0.0, 0.0), (320.0, 380.0), ShelfView::List);
    let from_b = dir.path().join(closed_b.to_string());
    let blob_b = store::write_blob(&from_b, "staged", "txt", b"cancel-me").unwrap();
    sh_b.items.push(Item { id: item_b, added: 3, kind: ItemKind::Text { blob: blob_b.clone(), preview: "cancel-me".into(), chars: 9, html: None } });
    s.shelves.push(sh_b);
    s.close(closed_b, false, 20);

    // Selecting while in-flight skips closed shelves currently being staged.
    assert_eq!(pick_closed_for_restore(&s, &[closed_b], None).map(|(id, _)| id), Some(closed_a));
    assert_eq!(pick_closed_for_restore(&s, &[closed_b], Some(closed_b)), None);

    // Partial failure keeps `closed_a` with only unmoved items and preserves `from_a`.
    let reloc_a = store::stage_item_blobs(&from_a, &to_dir, &s.closed[0].shelf.items);
    let out_a = apply_staged_restore(&mut s, closed_a, primary, &from_a, reloc_a);
    let RestoreOutcome::Merged { added_ids, cleanup } = out_a else { panic!("expected merge") };
    assert_eq!(added_ids, [item_ok]);
    let cleanup = cleanup.expect("good item source queued for cleanup");
    assert!(!cleanup.2, "directory must stay while unmoved items remain in closed shelf");
    assert!(s.closed.iter().any(|c| c.shelf.id == closed_a && c.shelf.items.len() == 1 && c.shelf.items[0].id == item_bad));

    // Destination disappearing while staging runs cancels merge, rolls back staged
    // destination blobs, and leaves closed shelf and source blob intact.
    let reloc_b = store::stage_item_blobs(&from_b, &to_dir, &s.closed[1].shelf.items);
    assert_eq!(reloc_b.staged_destinations.len(), 1);
    let staged_dst = reloc_b.staged_destinations[0].clone();
    assert!(staged_dst.is_file());
    s.shelves.clear();
    let out_b = apply_staged_restore(&mut s, closed_b, primary, &from_b, reloc_b);
    let RestoreOutcome::Cancelled { staged_destinations } = out_b else { panic!("expected cancel") };
    assert_eq!(staged_destinations, std::slice::from_ref(&staged_dst));
    store::rollback_staged_destinations(&staged_destinations);
    assert!(!staged_dst.exists(), "rollback removed staged destination copy");
    assert!(from_b.join(&blob_b).is_file(), "source blob preserved on cancellation");
    assert!(s.closed.iter().any(|c| c.shelf.id == closed_b && c.shelf.items.len() == 1));
}

#[test]
fn restoring_specific_shelf_minimizes_others_and_filters_icon_updates() {
    let mut s = StashState::default();
    let first = s.take_id();
    let second = s.take_id();
    let mut sh1 = Shelf::new(first, 1, None, (0.0, 0.0), (320.0, 380.0), ShelfView::List);
    sh1.minimized = true;
    let item1 = s.take_id();
    sh1.items.push(Item {
        id: item1,
        added: 1,
        kind: ItemKind::File { path: PathBuf::from("/tmp/a"), dir: false, mime: "text/plain".into() },
    });
    let mut sh2 = Shelf::new(second, 2, None, (10.0, 10.0), (320.0, 380.0), ShelfView::List);
    let item2 = s.take_id();
    sh2.items.push(Item {
        id: item2,
        added: 2,
        kind: ItemKind::File { path: PathBuf::from("/tmp/b"), dir: false, mime: "text/plain".into() },
    });
    s.shelves.push(sh1);
    s.shelves.push(sh2);

    // Selecting `first` minimizes `second` so reverse-order reconcile keeps `first` visible.
    assert!(set_only_shown_shelf(&mut s, first));
    assert!(!s.shelves[0].minimized);
    assert!(s.shelves[1].minimized);

    // Late icon results only insert items on currently shown shelves.
    let mut icons = HashMap::new();
    let changed = retain_shown_icons(
        &mut icons,
        &s,
        vec![
            (item1, Some(PathBuf::from("/icons/a.svg"))),
            (item2, Some(PathBuf::from("/icons/b.svg"))),
        ],
    );
    assert!(changed);
    assert!(icons.contains_key(&item1));
    assert!(!icons.contains_key(&item2), "minimized shelf icon result dropped");
}

#[test]
fn close_preserving_and_protected_ids_keep_restoring_and_inflight_shelves() {
    let mut s = StashState::default();
    let mut closed_ids = Vec::new();
    for i in 0..=model::CLOSED_KEEP {
        let id = s.take_id();
        let item = s.take_id();
        let mut sh = Shelf::new(id, i as u64, None, (0.0, 0.0), (320.0, 380.0), ShelfView::List);
        sh.items.push(Item { id: item, added: i as u64, kind: ItemKind::Url { url: format!("https://e.org/{i}"), title: None, icon: None } });
        s.shelves.push(sh);
        let protected = closed_ids.first().copied().into_iter().collect::<Vec<_>>();
        let (_, gone) = s.close_preserving(id, false, i as u64 + 1, &protected).unwrap();
        closed_ids.push(id);
        if i == model::CLOSED_KEEP {
            // Protected oldest closed shelf (`closed_ids[0]`) survived trim; next oldest (`closed_ids[1]`) was evicted instead.
            assert_eq!(gone, vec![closed_ids[1]]);
        }
    }
    assert!(s.closed.iter().any(|c| c.shelf.id == closed_ids[0]));

    let mut rt = Stash::default();
    rt.restoring_closed.push(11);
    rt.pending_cleanups.push((PathBuf::from("/tmp/stash/22"), Vec::new(), true));
    rt.in_flight_cleanups.push((PathBuf::from("/tmp/stash/33"), Vec::new(), true));
    assert_eq!(protected_shelf_ids(&rt), vec![11, 22, 33]);
}
