//! End to end inside a throwaway headless dwl, started as
//! `MANDARA_TEST_DWL=1 dwl -s '<this test binary> dwl::live --nocapture'`
//! with foot and wtype installed. Skipped otherwise. The same run covers a
//! dwl with the `ipc` patch and one as shipped: what the display offers
//! decides which.

use std::process::{Child, Command};
use std::time::{Duration, Instant};

use super::*;
use crate::backend::CompositorBackend;
use crate::ext_workspace::ExtWorkspaceDriver;
use crate::model::{ClientInfo, CompositorEvent, CompositorKind};

struct App(Child);

impl Drop for App {
    fn drop(&mut self) {
        let _ = self.0.kill();
        let _ = self.0.wait();
    }
}

fn foot(app_id: &str, title: &str) -> App {
    App(Command::new("foot").args(["-a", app_id, "-T", title, "sleep", "60"]).stdin(std::process::Stdio::null()).stderr(std::process::Stdio::null()).spawn().expect("foot is installed"))
}

/// Presses Alt (dwl's default modifier) with `mods` and `key`.
fn press(mods: &[&str], key: &str) {
    let mut command = Command::new("wtype");
    for m in ["alt"].iter().chain(mods) {
        command.args(["-M", m]);
    }
    assert!(command.args(["-k", key]).status().expect("wtype is installed").success());
}

fn wait(what: &str, holds: impl Fn() -> bool) {
    let deadline = Instant::now() + Duration::from_secs(5);
    while !holds() {
        assert!(Instant::now() < deadline, "{what}");
        std::thread::sleep(Duration::from_millis(10));
    }
}

#[test]
fn live_dwl_round_trip() {
    if std::env::var_os("MANDARA_TEST_DWL").is_none() {
        eprintln!("MANDARA_TEST_DWL isn't set; skipped");
        return;
    }
    assert_eq!(crate::detect(), Some(CompositorKind::Dwl));
    let patched = ipc::offered();
    let claimed = relay::claim_stdin();
    // The patched dwl writes nothing to its pipe, but it is still dwl's.
    assert!(claimed, "dwl's pipe was recognised");
    assert!(!relay::claim_stdin(), "and is claimed once");
    assert_eq!(std::fs::read_link("/proc/self/fd/0").unwrap(), std::path::Path::new("/dev/null"));

    let driver = ExtWorkspaceDriver::from_env(CompositorKind::Dwl).unwrap();
    let events = driver.subscribe_events();
    let shown = |monitor: &str| {
        let nav = driver.get_navigation_state().unwrap();
        let (_, NavigationModel::BitmaskTags { tags, active_layout, .. }) = nav.into_iter().find(|(name, _)| name == monitor).unwrap() else { panic!() };
        (tags.iter().filter(|t| t.active).map(|t| t.id).collect::<Vec<_>>(), tags, active_layout)
    };
    let client = |app_id: &str| -> Option<ClientInfo> { driver.get_all_clients().unwrap().into_iter().find(|c| c.app_id == app_id) };
    wait("both outputs report", || driver.get_navigation_state().is_ok_and(|n| n.len() == 2));
    let monitor = driver.get_monitors().unwrap().into_iter().find(|m| m.active).expect("one output is selected").name;
    assert_eq!(driver.missing_access(), (!patched).then_some(NEEDS_PATCH));
    assert_eq!(shown(&monitor).1.len(), if patched { 9 } else { 1 });

    let one = foot("one", "same title");
    wait("the first window is focused", || client("one").is_some_and(|c| c.focused && c.tags == [1] && c.monitor == monitor));
    let two = foot("two", "same title");
    wait("focus moves to the second", || client("two").is_some_and(|c| c.focused) && client("one").is_some_and(|c| !c.focused));
    assert_eq!(driver.get_active_client().unwrap().unwrap().app_id, "two");

    if patched {
        driver.select_primary(&monitor, 3).unwrap();
        wait("tag 3 alone", || shown(&monitor).0 == [3]);
        driver.toggle_secondary(&monitor, 1).unwrap();
        wait("tag 1 as well", || shown(&monitor).0 == [1, 3]);
        driver.toggle_secondary(&monitor, 3).unwrap();
        wait("tag 3 gone", || shown(&monitor).0 == [1]);
        driver.toggle_secondary(&monitor, 1).unwrap();
        wait("a window is focused again", || driver.get_active_client().unwrap().is_some());
        assert_eq!(shown(&monitor).0, [1], "the last tag shown stays");

        let focused = driver.get_active_client().unwrap().unwrap();
        driver.toggle_client_tag(None, 2).unwrap();
        wait("on tags 1 and 2", || client(&focused.app_id).is_some_and(|c| c.tags == [1, 2]));
        driver.move_client_to(Some(focused.id), 4).unwrap();
        wait("moved to tag 4", || shown(&monitor).1[3].client_count == 1 && shown(&monitor).1[0].client_count == 1);
        assert!(shown(&monitor).1[1].client_count == 0);
        // Now the other window has the focus; the moved one can't be retagged.
        wait("focus on the one left", || driver.get_active_client().unwrap().is_some_and(|c| c.id != focused.id));
        driver.move_client_to(Some(focused.id), 5).unwrap();
        std::thread::sleep(Duration::from_millis(300));
        let count = |tag: usize| shown(&monitor).1[tag - 1].client_count;
        assert!((count(4), count(5)) == (1, 0) || (count(4), count(5)) == (0, 1), "{:?}", shown(&monitor).1);
        eprintln!("moving an unfocused window: {}", if count(5) == 1 { "dwl's window control" } else { "refused" });

        let mut layouts = vec![shown(&monitor).2];
        for _ in 0..3 {
            let before = layouts.last().unwrap().clone();
            driver.cycle_layout(&monitor).unwrap();
            wait("the layout changes", || shown(&monitor).2 != before);
            layouts.push(shown(&monitor).2);
        }
        eprintln!("layouts: {layouts:?}");
        assert_eq!(layouts[0], layouts[3], "and comes round");
        let other = driver.get_monitors().unwrap().into_iter().find(|m| !m.active).unwrap().name;
        driver.select_primary(&other, 9).unwrap();
        wait("the other output's tags", || shown(&other).0 == [9]);
        assert_eq!(shown(&monitor).0, [1]);
        assert!(driver.select_primary(&monitor, 32).is_ok(), "queued; refused by the thread");
    } else {
        for refused in [driver.select_primary(&monitor, 2), driver.toggle_secondary(&monitor, 2), driver.move_client_to(None, 2), driver.toggle_client_tag(None, 2), driver.cycle_layout(&monitor)] {
            assert!(refused.is_err(), "nothing pretends to work");
        }
        press(&["shift"], "2");
        wait("the focused window left for tag 2", || client("one").is_some_and(|c| c.focused) && shown(&monitor).1.get(1).is_some_and(|t| t.occupied));
        press(&["ctrl"], "2");
        wait("tags 1 and 2 together", || shown(&monitor).0 == [1, 2]);
        press(&[], "m");
        wait("monocle", || shown(&monitor).2.starts_with('['));
        press(&[], "3");
        wait("tag 3", || shown(&monitor).0 == [3]);
        assert!(driver.get_active_client().unwrap().is_none(), "nothing is focused there");
        press(&[], "1");
        wait("back on tag 1", || shown(&monitor).0 == [1] && client("one").is_some_and(|c| c.focused));
    }
    drop((one, two));
    wait("both windows are gone", || driver.get_all_clients().unwrap().is_empty());
    wait("no window is focused", || driver.get_active_client().unwrap().is_none());
    let seen: Vec<CompositorEvent> = std::iter::from_fn(|| events.try_recv().ok()).collect();
    assert!(seen.iter().any(|e| matches!(e, CompositorEvent::Navigation { .. })) && seen.iter().any(|e| matches!(e, CompositorEvent::FocusedClient(Some(c)) if c.app_id == "two")));

    // A second connection (the next shell, or Studio) starts from the state.
    drop(driver);
    let next = ExtWorkspaceDriver::from_env(CompositorKind::Dwl).unwrap();
    wait("the state for a new connection", || next.get_navigation_state().is_ok_and(|n| n.iter().any(|(name, model)| *name == monitor && model.active_mask() == 1)));
    eprintln!("live dwl, patched: {patched}: passed");
}
