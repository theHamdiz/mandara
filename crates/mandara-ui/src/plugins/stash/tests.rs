// AI agents: follow the rules for plugin code in docs/performance.md.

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
    shelf.items.push(Item { id: item, added: 0, moved: 0, kind: ItemKind::Url { url: "https://example.org/a".into(), title: Some("A page".into()), icon: None } });
    s.shelves.push(shelf);
    let closed = s.take_id();
    let mut c = Shelf::new(closed, 0, None, (0.0, 0.0), (320.0, 380.0), ShelfView::Grid);
    let other = s.take_id();
    c.items.push(Item { id: other, added: 0, moved: 0, kind: ItemKind::Text { blob: "t.txt".into(), preview: "hello".into(), chars: 5, html: None } });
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
    sh_a.items.push(Item { id: item_ok, added: 1, moved: 0, kind: ItemKind::Text { blob: blob_ok, preview: "hello".into(), chars: 5, html: None } });
    sh_a.items.push(Item { id: item_bad, added: 2, moved: 0, kind: ItemKind::Text { blob: "missing.txt".into(), preview: "bad".into(), chars: 3, html: None } });
    s.shelves.push(sh_a);
    s.close(closed_a, false, 10);

    let mut sh_b = Shelf::new(closed_b, 2, None, (0.0, 0.0), (320.0, 380.0), ShelfView::List);
    let from_b = dir.path().join(closed_b.to_string());
    let blob_b = store::write_blob(&from_b, "staged", "txt", b"cancel-me").unwrap();
    sh_b.items.push(Item { id: item_b, added: 3, moved: 0, kind: ItemKind::Text { blob: blob_b.clone(), preview: "cancel-me".into(), chars: 9, html: None } });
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
        moved: 0,
        kind: ItemKind::File { path: PathBuf::from("/tmp/a"), dir: false, mime: "text/plain".into() },
    });
    let mut sh2 = Shelf::new(second, 2, None, (10.0, 10.0), (320.0, 380.0), ShelfView::List);
    let item2 = s.take_id();
    sh2.items.push(Item {
        id: item2,
        added: 2,
        moved: 0,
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
            ((item1, 0), Some(PathBuf::from("/icons/a.svg"))),
            ((item2, 0), Some(PathBuf::from("/icons/b.svg"))),
        ],
    );
    assert!(changed);
    assert!(icons.contains_key(&item1));
    assert!(!icons.contains_key(&item2), "minimized shelf icon result dropped");

    // Its file moved: the icon asked for before that comes last and is dropped.
    s.shelves[0].items[0].moved += 1;
    let icon = |moved, path: &str| vec![((item1, moved), Some(PathBuf::from(path)))];
    assert!(retain_shown_icons(&mut icons, &s, icon(1, "/icons/new.svg")));
    assert!(!retain_shown_icons(&mut icons, &s, icon(0, "/icons/old.svg")));
    assert_eq!(icons[&item1], Some(PathBuf::from("/icons/new.svg")));
}

/// A file that moves while its closed shelf is being restored is at its new
/// place on the restored one.
#[test]
fn a_restored_shelf_has_files_where_they_moved_meanwhile() {
    let mut s = StashState::default();
    let (primary, closed) = (s.take_id(), s.take_id());
    let shelf = |id| Shelf::new(id, 1, None, (0.0, 0.0), (320.0, 380.0), ShelfView::List);
    let mut old = shelf(closed);
    let file = |path: &str, mime: &str| ItemKind::File { path: path.into(), dir: false, mime: mime.into() };
    old.items = ["/a.txt", "/b.txt"].map(|path| Item { id: s.take_id(), added: 1, moved: 0, kind: file(path, "text/plain") }).into();
    s.shelves = vec![shelf(primary), old];
    s.close(closed, false, 10);

    let dir = tempfile::tempdir().unwrap();
    let reloc = store::stage_item_blobs(&dir.path().join("from"), &dir.path().join("to"), &s.closed[0].shelf.items);
    s.closed[0].shelf.items[0].kind = file("/new.png", "image/png");
    let out = apply_staged_restore(&mut s, closed, primary, dir.path(), reloc);
    assert!(matches!(out, RestoreOutcome::Merged { ref added_ids, .. } if added_ids.len() == 2));
    assert!(s.closed.is_empty());
    assert_eq!(s.shelves[0].items.iter().map(|i| i.kind.clone()).collect::<Vec<_>>(), [file("/new.png", "image/png"), file("/b.txt", "text/plain")]);
}

#[test]
fn close_preserving_and_protected_ids_keep_restoring_and_inflight_shelves() {
    let mut s = StashState::default();
    let mut closed_ids = Vec::new();
    for i in 0..=model::CLOSED_KEEP {
        let id = s.take_id();
        let item = s.take_id();
        let mut sh = Shelf::new(id, i as u64, None, (0.0, 0.0), (320.0, 380.0), ShelfView::List);
        sh.items.push(Item { id: item, added: i as u64, moved: 0, kind: ItemKind::Url { url: format!("https://e.org/{i}"), title: None, icon: None } });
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

#[test]
fn close_preserving_keeps_newly_closed_shelf_when_all_older_closed_shelves_are_protected() {
    let mut s = StashState::default();
    let mut older_ids = Vec::new();
    for i in 0..model::CLOSED_KEEP {
        let id = s.take_id();
        let item = s.take_id();
        let mut sh = Shelf::new(id, i as u64, None, (0.0, 0.0), (320.0, 380.0), ShelfView::List);
        sh.items.push(Item {
            id: item,
            added: i as u64,
            moved: 0,
            kind: ItemKind::Url { url: format!("https://e.org/old/{i}"), title: None, icon: None },
        });
        s.shelves.push(sh);
        s.close_preserving(id, false, i as u64 + 1, &older_ids).unwrap();
        older_ids.push(id);
    }
    assert_eq!(s.closed.len(), model::CLOSED_KEEP);

    // Every older closed shelf is protected: closing a 13th shelf must keep the newly
    // closed shelf (`newest`) via temporary overflow rather than evicting it.
    let newest = s.take_id();
    let item = s.take_id();
    let mut sh = Shelf::new(newest, 99, None, (0.0, 0.0), (320.0, 380.0), ShelfView::List);
    sh.items.push(Item { id: item, added: 99, moved: 0, kind: ItemKind::Url { url: "https://e.org/newest".into(), title: None, icon: None } });
    s.shelves.push(sh);
    let (_, gone) = s.close_preserving(newest, false, 100, &older_ids).unwrap();
    assert!(gone.is_empty());
    assert_eq!(s.closed.len(), model::CLOSED_KEEP + 1);
    assert!(s.closed.iter().any(|c| c.shelf.id == newest), "newly closed shelf must survive");

    // Once reservations clear (`older_ids[0]` unprotected), `trim_closed_preserving` trims back to CLOSED_KEEP.
    let trimmed = s.trim_closed_preserving(&older_ids[1..]);
    assert_eq!(trimmed, vec![older_ids[0]]);
    assert_eq!(s.closed.len(), model::CLOSED_KEEP);
    assert!(s.closed.iter().any(|c| c.shelf.id == newest));
}

#[test]
fn stash_session_save_and_scan_guards_reject_stale_completions() {
    // 1) Stale load completion from session 1 is rejected after stop/restart to session 2.
    let mut rt = Stash { running: true, session_id: 2, ..Default::default() };
    assert!(!can_apply_loaded_state(&rt, 1));
    assert!(can_apply_loaded_state(&rt, 2));
    rt.running = false;
    assert!(!can_apply_loaded_state(&rt, 2));

    // 2) Stale save error/success from previous session or save token never clobbers newer save state.
    let cleanup_old = vec![(PathBuf::from("/tmp/stash/9"), Vec::new(), true)];
    let cleanup_new = vec![(PathBuf::from("/tmp/stash/10"), Vec::new(), true)];
    let mut rt = Stash {
        running: true,
        session_id: 10,
        saving: true,
        active_save: Some((10, 42)),
        in_flight_cleanups: cleanup_new.clone(),
        ..Default::default()
    };

    let (cont, retry, trimmed) = finish_save_completion(&mut rt, 9, 41, Err((anyhow::anyhow!("stale stop"), cleanup_old)));
    assert!((cont, retry, trimmed) == (false, false, false));
    assert!(rt.saving);
    assert_eq!(rt.in_flight_cleanups, cleanup_new);
    assert!(!rt.dirty);
    assert!(rt.pending_cleanups.is_empty());

    let (cont, retry, _) = finish_save_completion(&mut rt, 10, 42, Err((anyhow::anyhow!("io"), cleanup_new.clone())));
    assert!((cont, retry) == (true, true));
    assert!(!rt.saving && rt.dirty && rt.active_save.is_none());
    assert_eq!(rt.pending_cleanups, cleanup_new);

    // A state that can't be written as text waits for the next change, not for the clock.
    let mut rt = Stash { running: true, session_id: 10, saving: true, active_save: Some((10, 43)), ..Default::default() };
    let unwritable = serde_json::to_string(&HashMap::from([((), ())])).unwrap_err();
    let (cont, retry, _) = finish_save_completion(&mut rt, 10, 43, Err((unwritable.into(), cleanup_new.clone())));
    assert!((cont, retry) == (true, false));
    assert!(!rt.saving && !rt.dirty);
    assert_eq!(rt.pending_cleanups, cleanup_new);

    // 2b) Successful save completion that trims overflowed closed shelves queues folder
    //     removals via `pending_cleanups` and marks `dirty = true` rather than deleting early.
    let mut overflow = StashState::default();
    let mut trimmed_ids = Vec::new();
    for i in 0..=model::CLOSED_KEEP {
        let id = overflow.take_id();
        let item = overflow.take_id();
        let mut sh = Shelf::new(id, i as u64, None, (0.0, 0.0), (320.0, 380.0), ShelfView::List);
        sh.items.push(Item { id: item, added: i as u64, moved: 0, kind: ItemKind::Url { url: format!("https://e.org/t/{i}"), title: None, icon: None } });
        overflow.closed.push(model::ClosedShelf { shelf: sh, closed: i as u64 + 1 });
        trimmed_ids.push(id);
    }
    let mut rt_trim = Stash {
        running: true,
        session_id: 11,
        saving: true,
        active_save: Some((11, 55)),
        state: overflow,
        ..Default::default()
    };
    let (cont, retry, did_trim) = finish_save_completion(&mut rt_trim, 11, 55, Ok(()));
    assert!((cont, retry, did_trim) == (true, false, true));
    assert_eq!(rt_trim.state.closed.len(), model::CLOSED_KEEP);
    assert!(rt_trim.dirty);
    assert_eq!(rt_trim.pending_cleanups, vec![(store::shelf_dir(trimmed_ids[0]), Vec::new(), true)]);

    // 3) Cache scans require running + loaded + matching session + latest scan_seq.
    let mut rt = Stash {
        running: true,
        session_id: 3,
        loaded: false,
        last_scan_seq: 5,
        ..Default::default()
    };
    assert!(!is_current_cache_scan(&rt, 3, 5), "unloaded session must reject cache eviction");

    rt.loaded = true;
    assert!(!is_current_cache_scan(&rt, 2, 5), "stale session rejected");
    assert!(!apply_cache_scan_over_limit(&mut rt, 3, 4, None), "older scan cannot clobber newer scan");
    assert!(apply_cache_scan_over_limit(&mut rt, 3, 5, Some(1234)));
    assert_eq!(rt.over_limit, Some(1234));
    // Older below-limit scan completing after newer scan leaves `over_limit` intact.
    assert!(!apply_cache_scan_over_limit(&mut rt, 3, 4, None));
    assert_eq!(rt.over_limit, Some(1234));
}

#[test]
fn can_open_on_outputs_waits_for_sized_outputs() {
    assert!(can_open_on_outputs(None));
    assert!(!can_open_on_outputs(Some(&[])));
    assert!(!can_open_on_outputs(Some(&[mandara_core::OutputGeometry {
        name: "HDMI-A-1".into(),
        x: 0,
        y: 0,
        width: 0,
        height: 1080,
        mode: None,
    }])));
    assert!(can_open_on_outputs(Some(&[mandara_core::OutputGeometry {
        name: "HDMI-A-1".into(),
        x: 0,
        y: 0,
        width: 1920,
        height: 1080,
        mode: None,
    }])));
}

#[test]
fn retained_shelf_output_plan_refreshes_on_resize_and_reopens_on_output_swap() {
    let d1 = Some(gpui::DisplayId::new(1));
    let d2 = Some(gpui::DisplayId::new(2));

    assert_eq!(
        plan_retained_shelf_output(Some("DP-1"), d1, (1920.0, 1080.0), (1500.0, 700.0, 320.0, 380.0), Some("DP-1".into()), d1, (1920.0, 1080.0)),
        ShelfOutputPlan::Keep
    );

    // Output shrank from 1920x1080 to 1280x720: refresh `out` and clamp shelf back inside output.
    match plan_retained_shelf_output(Some("DP-1"), d1, (1920.0, 1080.0), (1500.0, 700.0, 320.0, 380.0), Some("DP-1".into()), d1, (1280.0, 720.0)) {
        ShelfOutputPlan::RefreshOutput { output, out, rect } => {
            assert_eq!(output.as_deref(), Some("DP-1"));
            assert_eq!(out, (1280.0, 720.0));
            assert!(rect.0 + rect.2 <= 1280.0);
            assert!(rect.1 + rect.3 <= 720.0);
        }
        other => panic!("expected RefreshOutput, got {other:?}"),
    }

    // Replaced wl_output (different DisplayId) or fallback monitor triggers Reopen with clamped rect.
    assert_eq!(
        plan_retained_shelf_output(Some("DP-1"), d1, (1920.0, 1080.0), (100.0, 100.0, 320.0, 380.0), Some("DP-1".into()), d2, (1920.0, 1080.0)),
        ShelfOutputPlan::Reopen { rect: (100.0, 100.0, 320.0, 380.0) }
    );
    match plan_retained_shelf_output(Some("DP-1"), d1, (1920.0, 1080.0), (1500.0, 700.0, 320.0, 380.0), Some("HDMI-A-1".into()), d2, (1280.0, 720.0)) {
        ShelfOutputPlan::Reopen { rect } => {
            assert!(rect.0 + rect.2 <= 1280.0, "reopened rect x+w must fit smaller output: {rect:?}");
            assert!(rect.1 + rect.3 <= 720.0, "reopened rect y+h must fit smaller output: {rect:?}");
        }
        other => panic!("expected Reopen, got {other:?}"),
    }
}
