use std::io::{BufRead as _, BufReader};
use std::os::unix::net::UnixListener;
use std::sync::mpsc;
use std::time::Duration;

use super::*;

const SNAPSHOT: &str = include_str!("../../tests/fixtures/zoolander/snapshot.json");

fn state() -> State {
    State::from_snapshot(&serde_json::from_str(SNAPSHOT).unwrap()).unwrap()
}

fn event(line: &str) -> Value {
    serde_json::from_str(line).unwrap()
}

/// A stand-in for Zoolander's control socket: greets, reads one command and
/// answers it as `reply` says, line by line.
fn serve(replies: Vec<Vec<String>>) -> (tempfile::TempDir, ZoolanderDriver, mpsc::Receiver<String>) {
    let dir = tempfile::tempdir().unwrap();
    let socket = dir.path().join("zoolander-wayland-9.sock");
    let listener = UnixListener::bind(&socket).unwrap();
    let (tx, rx) = mpsc::channel();
    std::thread::spawn(move || {
        for reply in replies {
            let (mut stream, _) = listener.accept().unwrap();
            stream.write_all(b"ZLCTL 1\n").unwrap();
            let mut command = String::new();
            BufReader::new(stream.try_clone().unwrap()).read_line(&mut command).unwrap();
            // Before the answer: whoever reads it may look at the command at once.
            tx.send(command.trim_end().to_string()).unwrap();
            for line in reply {
                stream.write_all(format!("{line}\n").as_bytes()).unwrap();
            }
        }
    });
    (dir, ZoolanderDriver::new(socket), rx)
}

fn snapshot_line() -> String {
    SNAPSHOT.replace('\n', "")
}

fn watching() -> Vec<String> {
    vec!["OK watch".into(), snapshot_line()]
}

#[test]
fn the_socket_is_named_after_the_display() {
    let runtime = Path::new("/run/user/1000");
    let expected = Some(PathBuf::from("/run/user/1000/zoolander-wayland-1.sock"));
    assert_eq!(socket_path(runtime, OsStr::new("wayland-1")), expected);
    assert_eq!(socket_path(runtime, OsStr::new("/run/user/1000/wayland-1")), expected);
    assert_eq!(socket_path(runtime, OsStr::new("")), None);
}

#[test]
fn each_monitor_has_workspaces_of_its_own() {
    let navigation = state().navigation();
    assert_eq!(navigation.iter().map(|(name, _)| name.as_str()).collect::<Vec<_>>(), ["DP-1", "HDMI-A-1"]);
    let NavigationModel::Workspaces { workspaces } = &navigation[0].1 else { panic!("workspaces") };
    let shown: Vec<_> = workspaces.iter().map(|w| (w.name.as_str(), w.active, w.occupied, w.urgent, w.layout.as_str())).collect();
    // Numbers in their order, then names; the scratchpad isn't one of them.
    assert_eq!(shown, [("1", true, true, false, "dwindle"), ("2", false, true, true, "scrolling"), ("web", false, false, false, "custom")]);
    assert_eq!((workspaces[0].id, workspaces[1].id), (1, 2));
    assert!(crate::model::is_unnumbered(workspaces[2].id));
    // Two monitors may each have a "1": the same number, another workspace.
    let NavigationModel::Workspaces { workspaces } = &navigation[1].1 else { panic!("workspaces") };
    assert_eq!(workspaces.iter().map(|w| (w.id, w.occupied)).collect::<Vec<_>>(), [(1, false)]);
}

#[test]
fn windows_say_where_they_are_and_what_they_do() {
    let clients = state().clients();
    let find = |app: &str| clients.iter().find(|c| c.app_id == app).unwrap();
    let editor = find("editor");
    assert_eq!((editor.id, editor.tags.as_slice(), editor.focused, editor.monitor.as_str()), (101, [1].as_slice(), true, "DP-1"));
    assert_eq!(editor.geometry, Some((8, 40, 1264, 1392)));
    let notes = find("notes");
    assert!(notes.on_special && !notes.special_shown && notes.tags.is_empty());
    assert!(find("player").minimized);
    assert_eq!(state().focused().unwrap().app_id, "editor");
    let monitors = state().monitors();
    assert_eq!((monitors.len(), monitors[0].scale, monitors[0].active), (2, 1.5, true), "a monitor that is off isn't listed");
}

#[test]
fn an_event_with_the_whole_window_needs_no_new_snapshot() {
    let mut state = state();
    let title = r#"{"event":"window_title_changed","window":{"address":101,"app_id":"editor","title":"نص جديد","workspace":"1","output":"DP-1","x":8,"y":40,"width":1264,"height":1392}}"#;
    assert_eq!(state.apply(&event(title)).unwrap(), Change::Applied);
    assert_eq!(state.focused().unwrap().title, "نص جديد");
    assert_eq!(state.apply(&event(r#"{"event":"keyboard_layout_changed","group":1,"name":"Arabic"}"#)).unwrap(), Change::Applied);
    assert!(state.events().contains(&CompositorEvent::KeyboardLayout("Arabic".into())));
    // A window it hasn't seen, and whatever moves things about.
    assert_eq!(state.apply(&event(&title.replace("101", "999"))).unwrap(), Change::Everything);
    for line in [r#"{"event":"window_focused","address":null}"#, r#"{"event":"workspace_activated","workspace":{"number":2,"name":"2"}}"#, r#"{"event":"an_event_of_a_newer_version"}"#] {
        assert_eq!(state.apply(&event(line)).unwrap(), Change::Everything, "{line}");
    }
    assert_eq!(state.apply(&event(r#"{"event":"config_reloaded","ok":false,"message":"init.lua:3"}"#)).unwrap(), Change::None);
    assert!(state.apply(&event(r#"{"event":"window_title_changed"}"#)).is_err());
}

#[test]
fn two_names_never_share_an_id() {
    let workspaces: Vec<Value> = (0..300).map(|n| serde_json::json!({"name": format!("w{n}"), "output": "DP-1"})).chain([serde_json::json!({"name": "007", "output": "DP-1"})]).collect();
    let state = State::from_snapshot(&serde_json::json!({"event": "snapshot", "windows": [], "workspaces": workspaces, "monitors": {"outputs": [{"name": "DP-1"}]}})).unwrap();
    let NavigationModel::Workspaces { workspaces } = &state.navigation()[0].1 else { panic!("workspaces") };
    let ids: std::collections::BTreeSet<u32> = workspaces.iter().map(|w| w.id).collect();
    assert_eq!(ids.len(), 301);
    for w in workspaces {
        assert_eq!(state.workspace_name("DP-1", w.id).as_deref(), Some(w.name.as_str()));
    }
    assert_eq!(state.workspace_name("DP-1", 7).as_deref(), Some("7"), "a new number makes its workspace");
    assert_eq!(state.workspace_name("", 7), None, "no monitor has the focus");
}

#[test]
fn a_workspace_opens_on_the_monitor_that_was_clicked() {
    let ok = || vec!["OK true".to_string()];
    let (_dir, driver, asked) = serve(vec![watching(), ok(), watching(), ok(), watching(), vec!["OK false".into()]]);
    let web = crate::model::workspace_id("web");
    driver.select_primary("DP-1", web).unwrap();
    driver.select_primary("", 5).unwrap();
    assert!(driver.select_primary("HDMI-A-1", 1).unwrap_err().to_string().contains("nothing to do"));
    let asked: Vec<String> = asked.try_iter().collect();
    assert_eq!(asked, ["watch config_reloaded", "action workspace_on_monitor DP-1 web", "watch config_reloaded", "action workspace 5", "watch config_reloaded", "action workspace_on_monitor HDMI-A-1 1"]);
}

#[test]
fn a_window_moves_only_if_it_is_still_the_one_meant() {
    let (_dir, driver, asked) = serve(vec![watching(), vec!["OK true".into()], watching()]);
    driver.move_client_to(Some(102), 1).unwrap();
    assert!(driver.move_client_to(Some(4), 1).is_err());
    let asked: Vec<String> = asked.try_iter().collect();
    assert_eq!(asked[1], r#"eval local w=zl.get_windows()[2] return w~=nil and w.app_id=="browser" and w.workspace.name=="2" and zl.move_window_workspace("1",false,w.address)"#);
}

#[test]
fn a_layout_changes_on_the_monitor_that_was_clicked() {
    let ok = || vec!["OK true".to_string()];
    let (_dir, driver, asked) = serve(vec![watching(), vec!["OK spiral".into()], watching(), ok(), vec!["OK grid".into()]]);
    driver.cycle_layout("DP-1").unwrap();
    driver.cycle_layout("HDMI-A-1").unwrap();
    let asked: Vec<String> = asked.try_iter().collect();
    assert_eq!(asked[1..], ["action layout layout_cycle next", "watch config_reloaded", "action workspace_on_monitor HDMI-A-1 1", "action layout layout_cycle next"]);
}

#[test]
fn lua_text_and_commands_cannot_be_broken_out_of() {
    assert_eq!(lua_quote(r#"a"b\c"#), r#""a\"b\\c""#);
    assert_eq!(lua_quote("\n]]é"), "\"\\010]]\\195\\169\"");
    let driver = ZoolanderDriver::new("/nonexistent".into());
    for command in ["reload\nquit", "reload\r", "eval \0"] {
        assert!(driver.open(command).err().unwrap().to_string().contains("not one command line"), "{command:?}");
    }
    assert!(driver.open(&"x".repeat(MAX_COMMAND)).err().unwrap().to_string().contains("not one command line"));
}

#[test]
fn a_refusal_and_a_strange_server_are_errors() {
    let (_dir, driver, _asked) = serve(vec![vec!["ERR unknown action nope".into()], vec!["huh".into()]]);
    assert!(driver.dispatch_raw("nope", &[]).unwrap_err().to_string().contains("unknown action nope"));
    assert!(driver.reload_config().is_err());
}

#[test]
fn shortcuts_come_from_the_running_config() {
    let reply = "OK SUPER\u{1f}Return\u{1f}Open a terminal\u{1e}SUPER+SHIFT\u{1f}q\u{1f}\u{1e}\u{1f}XF86AudioPlay\u{1f}Play or pause\u{1e}\u{1f}\u{1f}";
    let (_dir, driver, asked) = serve(vec![vec![reply.into()]]);
    let binds = driver.live_binds().unwrap();
    assert_eq!(asked.recv().unwrap(), format!("eval {LIST_BINDS}"));
    assert_eq!(binds.iter().map(|b| (b.chord.as_str(), b.description.as_str())).collect::<Vec<_>>(), [("super+return", "Open a terminal"), ("shift+super+q", ""), ("xf86audioplay", "Play or pause")]);
    assert!(parse_binds("").is_empty());
}

#[test]
fn a_burst_of_moves_is_read_once_and_nothing_is_said_twice() {
    let moved = snapshot_line().replace(r#""focused_window":101"#, r#""focused_window":102"#);
    let mut first = watching();
    first.extend((0..40).map(|_| r#"{"event":"window_focused","address":102}"#.to_string()));
    let (_dir, driver, asked) = serve(vec![first, vec!["OK watch".into(), moved]]);
    let rx = driver.subscribe_events();
    let mut focus = Vec::new();
    let began = Instant::now();
    while focus.len() < 2 && began.elapsed() < Duration::from_secs(20) {
        match rx.try_recv() {
            Ok(CompositorEvent::FocusedClient(client)) => focus.push(client.unwrap().app_id),
            Ok(_) => {}
            Err(_) => std::thread::sleep(Duration::from_millis(5)),
        }
    }
    assert_eq!(focus, ["editor", "browser"]);
    assert_eq!(asked.try_iter().take(2).collect::<Vec<_>>(), ["watch", "watch config_reloaded"]);
}
