//! Output of a real scroll 1.12.22 (headless, two outputs): two windows in
//! columns of their own on workspace 1, then a third opened in vertical
//! mode; the scroller events of a mode change, two new workspaces and both
//! overviews.

use super::*;
use crate::backend::CompositorBackend as _;
use crate::model::{CompositorKind, NavigationModel};
use crate::sway::{SwayDriver, SwayWorkspace, clients, navigation};

fn fixture(name: &str) -> String {
    std::fs::read_to_string(std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures/scroll").join(name)).unwrap()
}

#[test]
fn a_workspace_shows_its_mode() {
    let workspaces: Vec<SwayWorkspace> = serde_json::from_str(&fixture("workspaces.json")).unwrap();
    let root: SwayNode = serde_json::from_str(&fixture("tree.json")).unwrap();
    let tree = tree(&root);
    let nav = navigation(&workspaces, &tree);
    let of = |output: &str| {
        let (_, NavigationModel::Workspaces { workspaces }) = nav.iter().find(|(o, _)| o == output).unwrap() else { panic!("{nav:?}") };
        workspaces.iter().map(|w| (w.id, w.layout.clone(), w.occupied, w.active)).collect::<Vec<_>>()
    };
    assert_eq!(of("HEADLESS-1"), [(1, "vertical".into(), true, true)]);
    assert_eq!(of("HEADLESS-2"), [(2, "horizontal".into(), false, true)]);
    let windows = clients(&workspaces, &tree);
    assert_eq!(windows.iter().map(|w| (w.app_id.as_str(), w.tags.as_slice(), w.focused)).collect::<Vec<_>>(), [("one", &[1][..], false), ("two", &[1], false), ("three", &[1], true)], "windows in columns are found");
}

#[test]
fn only_a_mode_change_needs_the_tree() {
    let events = fixture("scroller_events.jsonl");
    let changes: Vec<bool> = events.lines().map(|line| changes_layout(line.as_bytes()).unwrap()).collect();
    assert_eq!(changes.iter().filter(|c| **c).count(), 2, "{changes:?}");
    assert!(changes.len() > 4);
    assert!(changes_layout(b"{").is_err());
}

#[test]
fn the_driver_knows_which_compositor_it_drives() {
    let scroll = SwayDriver::scroll_with_socket("/nowhere/sock");
    assert_eq!(scroll.kind(), CompositorKind::Scroll);
    assert_eq!(SwayDriver::with_socket("/nowhere/sock").kind(), CompositorKind::Sway);
    assert_eq!(EVENTS[..6], crate::sway::EVENTS, "Sway's events, and one more");
}

/// A session's user services may know only the variable scroll shares with
/// Sway, or one left by a scroll that has quit.
#[test]
fn the_socket_is_found_by_either_name() {
    let dir = tempfile::tempdir().unwrap();
    let file = |name: &str| {
        let path = dir.path().join(name);
        std::fs::write(&path, "").unwrap();
        path.into_os_string()
    };
    let (own, shared, sways) = (file("scroll-ipc.1000.42.sock"), file("scroll-ipc.1000.43.sock"), file("sway-ipc.1000.7.sock"));
    let gone = dir.path().join("scroll-ipc.1000.1.sock").into_os_string();
    let found = |scroll: Option<&std::ffi::OsString>, sway: Option<&std::ffi::OsString>| {
        let var = |name: &str| if name == "SCROLLSOCK" { scroll.cloned() } else { sway.filter(|_| name == "SWAYSOCK").cloned() };
        SwayDriver::scroll_from(var).map(|driver| {
            assert_eq!(driver.kind(), CompositorKind::Scroll);
            driver.socket.into_os_string()
        })
    };
    assert_eq!(found(Some(&own), Some(&shared)).as_ref(), Some(&own));
    assert_eq!(found(None, Some(&shared)).as_ref(), Some(&shared), "only Sway's variable is set");
    assert_eq!(found(Some(&gone), Some(&shared)).as_ref(), Some(&shared), "its own names a socket that is gone");
    assert_eq!(found(None, Some(&sways)), None, "that is the Sway around it");
    assert_eq!(found(Some(&gone), None), None);
    assert_eq!(found(None, None), None);
}

/// End to end against a running scroll, when `MANDARA_TEST_SCROLLSOCK`
/// names its socket (a throwaway headless one: this switches its
/// workspaces). Skipped otherwise.
#[test]
fn live_scroll_round_trip() {
    use crate::model::CompositorEvent;
    let Some(socket) = std::env::var_os("MANDARA_TEST_SCROLLSOCK") else {
        eprintln!("MANDARA_TEST_SCROLLSOCK isn't set; skipped");
        return;
    };
    // With or without its own variable.
    assert_eq!(crate::detect(), Some(CompositorKind::Scroll));
    assert_eq!(SwayDriver::scroll_from_env().expect("its socket is found").socket.as_os_str(), socket);
    let driver = SwayDriver::scroll_with_socket(socket);
    let events = driver.subscribe_events();
    let shown = |id: u32, layout: Option<&str>| {
        let deadline = std::time::Instant::now() + std::time::Duration::from_secs(5);
        while std::time::Instant::now() < deadline {
            match events.try_recv() {
                Ok(CompositorEvent::Navigation { model: NavigationModel::Workspaces { workspaces }, .. }) => {
                    if workspaces.iter().any(|w| w.id == id && w.active && layout.is_none_or(|l| w.layout == l)) {
                        return true;
                    }
                }
                Ok(_) => {}
                Err(_) => std::thread::sleep(std::time::Duration::from_millis(5)),
            }
        }
        false
    };
    let output = driver.get_monitors().unwrap()[0].name.clone();
    driver.select_primary(&output, 7).unwrap();
    assert!(shown(7, Some("horizontal")), "workspace 7 through the event stream");
    driver.cycle_layout(&output).unwrap();
    assert!(shown(7, Some("vertical")), "the mode through scroll's own event");
    driver.cycle_layout(&output).unwrap();
    assert!(shown(7, Some("horizontal")));
    for _ in 0..2 {
        driver.dispatch_raw(OVERVIEW.0, OVERVIEW.1).unwrap();
    }
    driver.apply_cursor(Some("Adwaita"), Some(32)).unwrap();
    let refused = driver.dispatch_raw("frobnicate", &[]).unwrap_err().to_string();
    assert!(refused.starts_with("scroll: ") && refused.contains("frobnicate"), "{refused}");
    driver.reload_config().unwrap();
    driver.select_primary(&output, 1).unwrap();
    assert!(shown(1, None));
}
