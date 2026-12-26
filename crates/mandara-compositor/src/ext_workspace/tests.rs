use super::*;

#[test]
fn constructing_a_driver_never_connects_and_only_serves_its_compositors() {
    let display = Some(std::ffi::OsStr::new("/nonexistent/wayland-fixture"));
    for kind in [CompositorKind::Labwc, CompositorKind::Cosmic, CompositorKind::Jay] {
        let driver = ExtWorkspaceDriver::for_display(kind, display).unwrap();
        assert_eq!(driver.kind(), kind);
        assert!(driver.control.lock().unwrap().is_none(), "no thread before first use");
        assert!(ExtWorkspaceDriver::for_display(kind, None).is_none());
        assert!(ExtWorkspaceDriver::for_display(kind, Some(std::ffi::OsStr::new(""))).is_none());
    }
    assert!(ExtWorkspaceDriver::for_display(CompositorKind::Sway, display).is_none());
    assert_eq!(ExtWorkspaceDriver::for_display(CompositorKind::Cosmic, display).unwrap().thread_name(), "cosmic-workspaces");
}

#[test]
fn unsupported_requests_fail_at_once_without_a_thread() {
    let driver = ExtWorkspaceDriver::for_display(CompositorKind::Labwc, Some(std::ffi::OsStr::new("/nonexistent/wayland-fixture"))).unwrap();
    assert!(driver.cycle_layout("DP-1").is_err());
    assert!(driver.dispatch_raw("overview", &[]).is_err());
    assert!(driver.switch_keyboard_layout().is_err());
    assert!(driver.reload_config().is_ok());
    assert!(ExtWorkspaceDriver::for_display(CompositorKind::Jay, Some(std::ffi::OsStr::new("/nonexistent/wayland-fixture"))).unwrap().reload_config().is_err(), "Jay reloads only by its own means");
    let config = mandara_config::compositor::CompositorConfig::default();
    assert!(driver.sync_managed_config(&config, None).is_err(), "no drop-in for labwc");
    // labwc's state is in: its windows can't be moved.
    driver.shared.live().ready = true;
    assert!(driver.move_client_to(None, 2).is_err());
    assert!(driver.toggle_client_tag(Some(4), 2).is_err());
    assert!(driver.control.lock().unwrap().is_none(), "nothing was queued");
}

/// Whoever asks dwl for something it can't do hears it, not only the log.
#[test]
fn dwl_refuses_what_it_cannot_do_before_anything_is_queued() {
    use crate::dwl::{Output, Tag, View};
    let driver = ExtWorkspaceDriver::for_display(CompositorKind::Dwl, Some(std::ffi::OsStr::new("/nonexistent/wayland-fixture"))).unwrap();
    // A thread that has connected, whose queue is in the test's hands.
    let (jobs, queued) = std::sync::mpsc::sync_channel(COMMAND_QUEUE);
    let (_woken, wake) = std::io::pipe().unwrap();
    *driver.control.lock().unwrap() = Some(Control { jobs, wake });
    let error = |result: Result<()>| result.unwrap_err().to_string();
    assert!(driver.select_primary("", 1).is_err(), "not connected");

    let on = Output { selected: true, tags: vec![Tag { active: true, ..Tag::default() }], ..Output::default() };
    let view = |control| View { outputs: [("DP-1".to_string(), on.clone())].into(), layouts: vec!["[]=".into()], control, tags: 9 };
    driver.shared.live().ready = true;
    driver.shared.live().state.dwl = Some(view(false));
    assert_eq!(error(driver.select_primary("DP-1", 1)), dwl::NEEDS_PATCH);
    driver.shared.live().state.dwl = Some(view(true));
    assert!(error(driver.select_primary("DP-1", 12)).contains("12"));
    assert!(error(driver.toggle_secondary("", 10)).contains("10"));
    assert!(error(driver.select_primary("DP-9", 1)).contains("DP-9"));
    assert_eq!(error(driver.move_client_to(None, 2)), dwl::NO_WINDOW);
    assert_eq!(error(driver.toggle_client_tag(None, 2)), dwl::NO_WINDOW);
    assert!(driver.move_client_to(Some(4), 2).is_err(), "no such window");
    assert_eq!(error(driver.cycle_layout("DP-1")), dwl::ONE_LAYOUT);
    assert!(queued.try_recv().is_err(), "nothing was queued");

    driver.select_primary("DP-1", 9).unwrap();
    driver.toggle_secondary("", 2).unwrap();
    assert_eq!(queued.try_iter().collect::<Vec<_>>(), [Job::Ask { monitor: "DP-1".into(), ask: Ask::View(9) }, Job::Ask { monitor: String::new(), ask: Ask::ToggleView(2) }]);
}

#[test]
fn jay_says_when_its_config_still_hides_everything() {
    let driver = |kind| ExtWorkspaceDriver::for_display(kind, Some(std::ffi::OsStr::new("/nonexistent/wayland-fixture"))).unwrap();
    let jay = driver(CompositorKind::Jay);
    assert_eq!(jay.missing_access(), None, "not known before the first connection");
    jay.shared.live().ready = true;
    assert_eq!(jay.missing_access(), Some(JAY_ACCESS));
    (jay.shared.live().has_workspaces, jay.shared.live().has_windows) = (true, true);
    assert_eq!(jay.missing_access(), None);
    let labwc = driver(CompositorKind::Labwc);
    labwc.shared.live().ready = true;
    assert_eq!(labwc.missing_access(), None);
}

#[test]
fn the_reconnect_pause_ends_early_when_the_driver_is_gone() {
    let (reader, writer) = std::io::pipe().unwrap();
    let start = std::time::Instant::now();
    assert!(pause(&reader, Duration::from_millis(20)), "a plain timeout keeps going");
    assert!(start.elapsed() >= Duration::from_millis(20));
    drop(writer);
    let start = std::time::Instant::now();
    assert!(!pause(&reader, Duration::from_secs(30)));
    assert!(start.elapsed() < Duration::from_secs(5));
}

#[test]
fn a_wake_byte_does_not_end_the_pause() {
    let (reader, mut writer) = std::io::pipe().unwrap();
    writer.write_all(&[1]).unwrap();
    assert!(pause(&reader, Duration::from_millis(20)));
}

/// Runs against a real labwc or cosmic-comp started in an isolated,
/// headless session (its own `XDG_RUNTIME_DIR` with the marker file),
/// never the desktop's own: `MANDARA_EXT_WORKSPACE_TEST=labwc|cosmic`.
#[test]
#[ignore = "requires an isolated headless labwc or cosmic-comp and its marker"]
fn real_compositor_lists_switches_and_tracks_windows() {
    let runtime = std::env::var_os("XDG_RUNTIME_DIR").map(std::path::PathBuf::from).unwrap();
    assert!(runtime.starts_with("/tmp") || runtime.starts_with("/var/tmp"), "not the desktop's runtime directory");
    assert_eq!(std::fs::read_to_string(runtime.join(".mandara-ext-workspace-test")).unwrap().trim(), "mandara isolated ext-workspace test");
    let kind = match std::env::var("MANDARA_EXT_WORKSPACE_TEST").as_deref() {
        Ok("cosmic") => CompositorKind::Cosmic,
        _ => CompositorKind::Labwc,
    };
    let driver = ExtWorkspaceDriver::from_env(kind).unwrap();
    let nav = driver.get_navigation_state().unwrap();
    eprintln!("navigation: {nav:#?}");
    assert!(!nav.is_empty(), "an output with workspaces");
    let events = driver.subscribe_events();
    let (monitor, model) = nav[0].clone();
    let NavigationModel::Workspaces { workspaces } = &model else { panic!("workspaces expected") };
    assert!(workspaces.len() >= 2, "the fixture config has several workspaces: {workspaces:?}");
    let target = workspaces.iter().find(|w| !w.active).unwrap().id;
    driver.select_primary(&monitor, target).unwrap();
    // Events arrive on the compositor's schedule: wait for them, bounded.
    let settled = |done: &dyn Fn() -> bool| {
        let deadline = std::time::Instant::now() + Duration::from_secs(5);
        while !done() && std::time::Instant::now() < deadline {
            while events.try_recv().is_ok() {}
            std::thread::sleep(Duration::from_millis(20));
        }
        done()
    };
    assert!(settled(&|| driver.get_navigation_state().unwrap().iter().any(|(m, n)| *m == monitor && n.contains_active(&[target]))), "workspace {target} became active on {monitor}");
    if let Ok(app) = std::env::var("MANDARA_EXT_WORKSPACE_WINDOW") {
        let placed = || driver.get_all_clients().unwrap().iter().any(|c| c.app_id == app && !c.monitor.is_empty() && (kind == CompositorKind::Labwc || !c.tags.is_empty()));
        assert!(settled(&placed), "the fixture window is listed with its output (and, on COSMIC, its workspace): {:#?}", driver.get_all_clients());
        if kind == CompositorKind::Cosmic {
            let window = driver.get_all_clients().unwrap().into_iter().find(|c| c.app_id == app).unwrap();
            let home = window.tags[0];
            let other = workspaces.iter().map(|w| w.id).find(|id| *id != home).unwrap();
            // The workspace object at that position now: COSMIC renumbers
            // its dynamic workspaces once the window's old one empties.
            let key = |live: &Live| {
                let output = live.state.outputs.iter().find(|(_, o)| o.name == window.monitor).map(|(id, _)| *id).unwrap();
                live.state.workspaces_on(output)[usize::try_from(other).unwrap() - 1].0
            };
            let target = key(&driver.shared.live());
            // Moved to another workspace through COSMIC's manager.
            driver.move_client_to(Some(window.id), other).unwrap();
            let id = u32::try_from(window.id).unwrap();
            assert!(settled(&|| driver.shared.live().state.windows.get(&id).is_some_and(|w| w.workspaces == [target])), "the window moved to workspace {other}");
        }
    }
    eprintln!("clients: {:#?}", driver.get_all_clients().unwrap());
    eprintln!("monitors: {:#?}", driver.get_monitors().unwrap());
}

fn settled(done: &dyn Fn() -> bool) -> bool {
    let deadline = std::time::Instant::now() + Duration::from_secs(5);
    while !done() && std::time::Instant::now() < deadline {
        std::thread::sleep(Duration::from_millis(20));
    }
    done()
}

/// Runs against a real, isolated, headless Jay with two outputs and one
/// open `foot` window named in `MANDARA_JAY_WINDOW` (its app id).
/// `MANDARA_JAY_ACCESS` says how the test was started: `none` (no client
/// rule), `rule` (the rule Mandara shows) or `privileged`.
#[test]
#[ignore = "requires an isolated headless Jay and its marker"]
fn real_jay_lists_creates_switches_and_places_windows() {
    let runtime = std::env::var_os("XDG_RUNTIME_DIR").map(std::path::PathBuf::from).unwrap();
    assert!(runtime.starts_with("/tmp") || runtime.starts_with("/var/tmp"), "not the desktop's runtime directory");
    assert_eq!(std::fs::read_to_string(runtime.join(".mandara-ext-workspace-test")).unwrap().trim(), "mandara isolated ext-workspace test");
    assert_eq!(crate::detect(), Some(CompositorKind::Jay), "the display's owner names it");
    let access = std::env::var("MANDARA_JAY_ACCESS").unwrap();
    let app = std::env::var("MANDARA_JAY_WINDOW").unwrap();
    let driver = ExtWorkspaceDriver::from_env(CompositorKind::Jay).unwrap();
    let nav = driver.get_navigation_state().unwrap();
    assert_eq!(nav.len(), 2, "both outputs: {nav:#?}");
    assert_eq!(driver.get_monitors().unwrap().len(), 2);
    if access == "none" {
        assert_eq!(driver.missing_access(), Some(JAY_ACCESS));
        assert!(driver.get_all_clients().unwrap().is_empty());
        return;
    }
    assert_eq!(driver.missing_access(), None);
    let on = |monitor: &str, id: u32| driver.get_navigation_state().unwrap().iter().any(|(m, n)| m == monitor && n.contains_active(&[id]));
    let find = || driver.get_all_clients().unwrap().into_iter().find(|c| c.app_id == app);
    assert!(settled(&|| find().is_some_and(|c| !c.monitor.is_empty())), "{:#?}", driver.get_all_clients());
    let window = find().unwrap();
    eprintln!("window: {window:#?}");
    let home = driver.get_navigation_state().unwrap().into_iter().find(|(m, _)| *m == window.monitor).unwrap().1.active_ids().next().unwrap();
    if access == "privileged" {
        assert_eq!(window.tags, [home], "the tree names the workspace");
        assert!(window.geometry.is_some_and(|(_, _, w, h)| w > 0 && h > 0));
    } else {
        assert!(window.tags.is_empty(), "the standard protocols don't");
    }
    // A number that isn't there is created and shown; the one left behind
    // keeps its window, so it stays and counts as occupied.
    driver.select_primary(&window.monitor, 7).unwrap();
    assert!(settled(&|| on(&window.monitor, 7)), "{:#?}", driver.get_navigation_state());
    assert!(settled(&|| {
        let nav = driver.get_navigation_state().unwrap();
        nav.iter().any(|(m, n)| *m == window.monitor && matches!(n, NavigationModel::Workspaces { workspaces } if workspaces.iter().any(|w| w.id == home && w.occupied && !w.active) && workspaces.iter().any(|w| w.id == 7 && !w.occupied)))
    }), "{:#?}", driver.get_navigation_state());
    // Back: the empty workspace goes away.
    driver.select_primary("", home).unwrap();
    assert!(settled(&|| on(&window.monitor, home)));
    assert!(settled(&|| !driver.get_navigation_state().unwrap().iter().any(|(_, n)| matches!(n, NavigationModel::Workspaces { workspaces } if workspaces.iter().any(|w| w.id == 7)))), "{:#?}", driver.get_navigation_state());
    assert!(driver.move_client_to(None, 7).is_err());
    if access == "privileged" && let Ok(moved) = std::env::var("MANDARA_JAY_MOVED") {
        // The runner moves the window with Jay's own shortcut meanwhile.
        std::fs::write(&moved, "ready").unwrap();
        assert!(settled(&|| find().is_some_and(|c| c.tags != [home])), "the window's new workspace arrived: {:#?}", find());
    }
}
