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
    sh_b.items.push(Item { id: item_b, added: 3, kind: ItemKind::Url { url: "https://mandara.dev".into(), title: None, icon: None } });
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

    // Destination disappearing while staging runs cancels merge and leaves closed shelf untouched.
    let from_b = dir.path().join(closed_b.to_string());
    let reloc_b = store::stage_item_blobs(&from_b, &to_dir, &s.closed[1].shelf.items);
    s.shelves.clear();
    let out_b = apply_staged_restore(&mut s, closed_b, primary, &from_b, reloc_b);
    assert!(matches!(out_b, RestoreOutcome::Cancelled { .. }));
    assert!(s.closed.iter().any(|c| c.shelf.id == closed_b && c.shelf.items.len() == 1));
}
