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

fn wait(what: &str, mut holds: impl FnMut() -> bool) {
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
    #[cfg(target_os = "linux")]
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
        // Now the other window has the focus; the moved one can only be
        // moved again by a dwl that focuses windows when asked.
        wait("focus on the one left", || driver.get_active_client().unwrap().is_some_and(|c| c.id != focused.id));
        let moved = driver.move_client_to(Some(focused.id), 5);
        std::thread::sleep(Duration::from_millis(300));
        let count = |tag: usize| shown(&monitor).1[tag - 1].client_count;
        assert_eq!((count(4), count(5)), if moved.is_ok() { (0, 1) } else { (1, 0) }, "{moved:?}: {:?}", shown(&monitor).1);
        eprintln!("moving an unfocused window: {}", moved.map_or_else(|err| err.to_string(), |()| "dwl's window control".into()));
        driver.select_primary(&monitor, 1).unwrap();
        wait("tag 1 alone", || shown(&monitor).0 == [1]);
        for refused in [driver.select_primary(&monitor, 10), driver.move_client_to(None, 12), driver.toggle_client_tag(None, 31), driver.select_primary("nowhere", 1)] {
            eprintln!("refused: {}", refused.unwrap_err());
        }

        // Quick ones add up.
        driver.toggle_secondary(&monitor, 2).unwrap();
        driver.toggle_secondary(&monitor, 3).unwrap();
        wait("tags 1, 2 and 3", || shown(&monitor).0 == [1, 2, 3]);
        driver.toggle_secondary(&monitor, 2).unwrap();
        driver.toggle_secondary(&monitor, 3).unwrap();
        wait("tag 1 again", || shown(&monitor).0 == [1]);

        let mut layouts = vec![shown(&monitor).2];
        for _ in 0..3 {
            let before = layouts.last().unwrap().clone();
            driver.cycle_layout(&monitor).unwrap();
            wait("the layout changes", || shown(&monitor).2 != before);
            layouts.push(shown(&monitor).2);
        }
        eprintln!("layouts: {layouts:?}");
        assert_eq!(layouts[0], layouts[3], "and comes round");
        driver.cycle_layout(&monitor).unwrap();
        driver.cycle_layout(&monitor).unwrap();
        wait("two layouts on", || shown(&monitor).2 == layouts[2]);
        driver.cycle_layout(&monitor).unwrap();
        wait("the first layout", || shown(&monitor).2 == layouts[0]);
        let other = driver.get_monitors().unwrap().into_iter().find(|m| !m.active).unwrap().name;
        driver.select_primary(&other, 9).unwrap();
        wait("the other output's tags", || shown(&other).0 == [9]);
        assert_eq!(shown(&monitor).0, [1]);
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

/// A restart without the supervisor, as shipped: dwl says nothing while
/// nothing changes, so the next process has to know the state from the one
/// it replaces. Set `MANDARA_TEST_DWL_RESTART` to run it.
#[test]
fn live_dwl_restart_keeps_the_tags() {
    const REPLACED: &str = "MANDARA_TEST_DWL_REPLACED";
    if std::env::var_os("MANDARA_TEST_DWL_RESTART").is_none() {
        eprintln!("MANDARA_TEST_DWL_RESTART isn't set; skipped");
        return;
    }
    assert!(relay::claim_stdin(), "dwl's pipe was recognised");
    if std::env::var_os(REPLACED).is_none() {
        let mut relay = relay::Relay::connect().unwrap();
        wait("both outputs report", || {
            relay_state(&mut relay).is_some_and(|view| view.outputs.len() == 2)
        });
        press(&[], "3");
        wait("tag 3", || relay_state(&mut relay).is_some_and(|view| view.selected().is_some_and(|(_, o)| o.shown() == 0b100)));
        let failed = relay::replace_process(Command::new("/nowhere/mandara"));
        assert_eq!(failed.kind(), std::io::ErrorKind::NotFound);
        let mut relay = relay::Relay::connect().expect("still read here after a restart that failed");
        press(&[], "4");
        wait("tag 4", || relay_state(&mut relay).is_some_and(|view| view.selected().is_some_and(|(_, o)| o.shown() == 0b1000)));
        let mut again = Command::new(std::env::current_exe().unwrap());
        again.args(std::env::args_os().skip(1)).env(REPLACED, "1");
        panic!("{}", relay::replace_process(again));
    }
    // Nothing has changed since.
    let mut relay = relay::Relay::connect().unwrap();
    std::thread::sleep(Duration::from_millis(200));
    let view = relay_state(&mut relay).unwrap();
    assert_eq!(view.outputs.len(), 2);
    assert_eq!(view.selected().unwrap().1.shown(), 0b1000);
    press(&[], "2");
    wait("and what comes next", || relay_state(&mut relay).is_some_and(|view| view.selected().is_some_and(|(_, o)| o.shown() == 0b10)));
    // What a dwl shortcut starts, and a second Mandara, leave both alone.
    assert!(!relay::claim_stdin());
    eprintln!("live dwl, restarted: passed");
}

fn relay_state(relay: &mut relay::Relay) -> Option<View> {
    relay.read().ok()?;
    Some(relay.status.view(|_| true))
}

/// One of two outputs is unplugged, by the command in
/// `MANDARA_TEST_DWL_UNPLUG` (dwl run inside another compositor: closing one
/// of its windows destroys that output). The patched dwl destroys its object
/// for the output before the output itself, so anything sent to that object
/// afterwards would end the connection.
#[test]
fn live_dwl_survives_an_unplugged_output() {
    let Some(unplug) = std::env::var_os("MANDARA_TEST_DWL_UNPLUG") else {
        eprintln!("MANDARA_TEST_DWL_UNPLUG isn't set; skipped");
        return;
    };
    let options = crate::ext_workspace::Options { workspaces: false, jay: false, dwl: true };
    let mut session = crate::ext_workspace::Session::open(options).unwrap();
    assert!(session.can_ask_dwl(), "this needs the ipc patch");
    assert_eq!(session.state().navigation().len(), 2);
    assert!(Command::new("sh").arg("-c").arg(unplug).status().unwrap().success());
    let deadline = Instant::now() + Duration::from_secs(5);
    while session.state().navigation().len() != 1 {
        assert!(Instant::now() < deadline, "the output never went");
        session.roundtrip().expect("the connection is alive while the output goes");
        std::thread::sleep(Duration::from_millis(10));
    }
    // What was sent while handling it has been answered by now.
    for _ in 0..3 {
        session.roundtrip().expect("the connection outlives the output");
    }
    session.ask_dwl("", ipc::Ask::View(2)).unwrap();
    session.roundtrip().expect("and still takes requests");
    let NavigationModel::BitmaskTags { tags, .. } = &session.state().navigation()[0].1 else { panic!() };
    assert!(tags[1].active, "{tags:?}");
    eprintln!("live dwl, one output unplugged: passed");
}
