use std::collections::BTreeMap;
use std::sync::atomic::{AtomicUsize, Ordering};

use bytes::{Bytes, BytesMut};

use super::state::tests::fixture;
use super::*;

/// A small stand-in for Pinnacle's gRPC server on a socket of its own: it
/// answers from a [`State`], records what it was asked to do, and sends
/// signals only to a stream that asked for one, as Pinnacle does.
struct Fake {
    dir: tempfile::TempDir,
    shared: Arc<FakeShared>,
    stop: Option<tokio::sync::oneshot::Sender<()>>,
    thread: Option<std::thread::JoinHandle<()>>,
}

struct FakeShared {
    state: Mutex<State>,
    actions: Mutex<Vec<(String, Vec<u8>)>>,
    asked: AtomicUsize,
    streams: AtomicUsize,
    /// HTTP/2 streams a connection may have open.
    limit: u32,
    /// How long the first answer of a connection takes.
    slow: Duration,
    /// The service whose requests are never answered.
    mute: &'static str,
    signals: tokio::sync::broadcast::Sender<(&'static str, Vec<u8>)>,
}

fn framed(message: &[u8]) -> Bytes {
    let mut out = vec![0];
    out.extend_from_slice(&u32::try_from(message.len()).unwrap().to_be_bytes());
    out.extend_from_slice(message);
    out.into()
}

impl FakeShared {
    fn answer(&self, path: &str, request: &[u8]) -> Vec<u8> {
        let mut state = self.state.lock().unwrap();
        let id = || Id::decode(request).unwrap().id;
        let output = |state: &State| state.outputs.iter().find(|o| o.name == Text::decode(request).unwrap().text).cloned().unwrap();
        let (service, method) = path.rsplit_once('/').unwrap();
        self.asked.fetch_add(1, Ordering::Relaxed);
        match (service.rsplit('.').next().unwrap(), method) {
            ("OutputService", "Get") => Texts { texts: state.outputs.iter().map(|o| o.name.clone()).collect() }.encode_to_vec(),
            ("OutputService", "GetEnabled") => Flag { on: output(&state).width > 0 }.encode_to_vec(),
            ("OutputService", "GetLoc") => MaybePoint { point: Some(Point { x: output(&state).x, y: 0 }) }.encode_to_vec(),
            ("OutputService", "GetLogicalSize") => MaybeSize { size: Some(Size { width: output(&state).width as u32, height: 1080 }) }.encode_to_vec(),
            ("OutputService", "GetScale") => Scale { scale: 1.5 }.encode_to_vec(),
            ("OutputService", "GetFocused") => Flag { on: output(&state).focused }.encode_to_vec(),
            ("OutputService", "GetTagIds") => Ids { ids: output(&state).tags }.encode_to_vec(),
            ("TagService", "GetName") => Text { text: state.tags[&id()].name.clone() }.encode_to_vec(),
            ("TagService", "GetActive") => Flag { on: state.tags[&id()].active }.encode_to_vec(),
            ("WindowService", "Get") => Ids { ids: state.windows.keys().copied().collect() }.encode_to_vec(),
            // A window that closed meanwhile answers with nothing.
            ("WindowService", "GetTitle") => Text { text: state.windows.get(&id()).map(|w| w.title.clone()).unwrap_or_default() }.encode_to_vec(),
            ("WindowService", "GetAppId") => Text { text: state.windows.get(&id()).map(|w| w.app_id.clone()).unwrap_or_default() }.encode_to_vec(),
            ("WindowService", "GetLayoutMode") => Number { value: state.windows.get(&id()).map_or(0, |w| w.mode) }.encode_to_vec(),
            ("WindowService", "GetTagIds") => Ids { ids: state.windows.get(&id()).map(|w| w.tags.clone()).unwrap_or_default() }.encode_to_vec(),
            ("WindowService", "GetFocused") => Flag { on: state.windows.get(&id()).is_some_and(|w| w.focused) }.encode_to_vec(),
            ("WindowService", "GetLoc") => MaybePoint { point: state.windows.get(&id()).and_then(|w| w.rect).map(|r| Point { x: r.0, y: r.1 }) }.encode_to_vec(),
            ("WindowService", "GetSize") => MaybeSize { size: Some(Size { width: 10, height: 10 }) }.encode_to_vec(),
            ("InputService", "GetBindInfos") => binds().encode_to_vec(),
            _ => {
                if method == "MoveToTag" {
                    let moved = WindowTag::decode(request).unwrap();
                    state.windows.get_mut(&moved.window).unwrap().tags = vec![moved.tag];
                }
                self.actions.lock().unwrap().push((method.into(), request.to_vec()));
                Vec::new()
            }
        }
    }
}

async fn message(body: &mut h2::RecvStream, buffer: &mut BytesMut) -> Option<Vec<u8>> {
    loop {
        if buffer.len() >= 5 {
            let len = u32::from_be_bytes(buffer[1..5].try_into().unwrap()) as usize;
            if buffer.len() >= 5 + len {
                return Some(buffer.split_to(5 + len)[5..].to_vec());
            }
        }
        let chunk = body.data().await?.ok()?;
        body.flow_control().release_capacity(chunk.len()).unwrap();
        buffer.extend_from_slice(&chunk);
    }
}

async fn respond(shared: Arc<FakeShared>, request: http::Request<h2::RecvStream>, mut respond: h2::server::SendResponse<Bytes>) {
    let path = request.uri().path().to_string();
    let mut body = request.into_body();
    let mut buffer = BytesMut::new();
    let response = http::Response::builder().header("content-type", "application/grpc").body(()).unwrap();
    if let Some(name) = path.strip_prefix(SIGNALS) {
        let mut signals = shared.signals.subscribe();
        let mut send = respond.send_response(response, false).unwrap();
        shared.streams.fetch_add(1, Ordering::SeqCst);
        while let Some(ready) = message(&mut body, &mut buffer).await {
            assert_eq!(Number::decode(&ready[..]).unwrap().value, READY);
            let signal = loop {
                let signal = tokio::select! {
                    signal = signals.recv() => signal.unwrap(),
                    // The next request can't come before the signal: this
                    // is the other side going away.
                    _ = message(&mut body, &mut buffer) => (name, b"end".to_vec()),
                };
                if signal.0 == name {
                    break signal.1;
                }
            };
            if signal == b"end" || send.send_data(framed(&signal), false).is_err() {
                break;
            }
        }
        shared.streams.fetch_sub(1, Ordering::SeqCst);
        let _ = send.send_trailers(ok());
        return;
    }
    let request = message(&mut body, &mut buffer).await.unwrap();
    if !shared.mute.is_empty() && path.contains(shared.mute) {
        return std::future::pending().await;
    }
    if path.ends_with("OutputService/Get") {
        tokio::time::sleep(shared.slow).await;
    }
    let answer = shared.answer(&path, &request);
    let mut send = respond.send_response(response, false).unwrap();
    send.send_data(framed(&answer), false).unwrap();
    send.send_trailers(ok()).unwrap();
}

fn ok() -> http::HeaderMap {
    http::HeaderMap::from_iter([(http::HeaderName::from_static("grpc-status"), http::HeaderValue::from_static("0"))])
}

impl Fake {
    fn start(state: State) -> Self {
        Self::with(state, 1000, Duration::ZERO, "")
    }

    fn with(state: State, limit: u32, slow: Duration, mute: &'static str) -> Self {
        let mut fake = Self {
            dir: tempfile::tempdir().unwrap(),
            shared: Arc::new(FakeShared { state: Mutex::new(state), actions: Mutex::default(), asked: AtomicUsize::new(0), streams: AtomicUsize::new(0), limit, slow, mute, signals: tokio::sync::broadcast::channel(64).0 }),
            stop: None,
            thread: None,
        };
        fake.serve();
        fake
    }

    fn socket(&self) -> PathBuf {
        self.dir.path().join("grpc.sock")
    }

    fn serve(&mut self) {
        let _ = std::fs::remove_file(self.socket());
        let listener = std::os::unix::net::UnixListener::bind(self.socket()).unwrap();
        listener.set_nonblocking(true).unwrap();
        let (stop, mut stopped) = tokio::sync::oneshot::channel();
        let shared = self.shared.clone();
        self.stop = Some(stop);
        self.thread = Some(std::thread::spawn(move || {
            tokio::runtime::Builder::new_current_thread().enable_all().build().unwrap().block_on(async move {
                let listener = tokio::net::UnixListener::from_std(listener).unwrap();
                loop {
                    let stream = tokio::select! {
                        accepted = listener.accept() => accepted.unwrap().0,
                        _ = &mut stopped => return,
                    };
                    let shared = shared.clone();
                    tokio::spawn(async move {
                        let mut connection = h2::server::Builder::new().max_concurrent_streams(shared.limit).handshake(stream).await.unwrap();
                        while let Some(Ok((request, send))) = connection.accept().await {
                            tokio::spawn(respond(shared.clone(), request, send));
                        }
                    });
                }
            });
        }));
    }

    fn stop(&mut self) {
        drop(self.stop.take());
        self.thread.take().unwrap().join().unwrap();
        self.shared.streams.store(0, Ordering::SeqCst);
    }

    fn signal(&self, name: &'static str, message: &impl Message) {
        self.shared.signals.send((name, message.encode_to_vec())).unwrap();
    }

    /// Every stream is open and the driver's opening reads are over.
    fn quiet(&self) {
        assert!(until(|| self.shared.streams.load(Ordering::SeqCst) == 13));
        let mut last = 0;
        assert!(until(|| {
            let asked = self.shared.asked.load(Ordering::Relaxed);
            std::thread::sleep(SETTLE * 3);
            std::mem::replace(&mut last, asked) == asked
        }));
    }
}

fn until(mut done: impl FnMut() -> bool) -> bool {
    let deadline = std::time::Instant::now() + Duration::from_secs(10);
    while std::time::Instant::now() < deadline {
        if done() {
            return true;
        }
        std::thread::sleep(Duration::from_millis(5));
    }
    done()
}

fn binds() -> BindInfos {
    let bind = |mods: &[i32], key: &str, layer: Option<&str>, properties: BindProperties| BindInfo {
        bind: Some(Bind { mods: mods.to_vec(), layer: layer.map(Into::into), properties: Some(properties), key: Some(BindKey { code: None, name: Some(key.into()) }) }),
    };
    BindInfos {
        infos: vec![
            bind(&[4], "Return", None, BindProperties { group: Some("Process".into()), description: Some("Spawn a terminal".into()), ..Default::default() }),
            bind(&[4, 1], "q", None, BindProperties { quit: Some(true), ..Default::default() }),
            bind(&[4], "r", Some("resize"), BindProperties::default()),
            // A mouse button has no key.
            BindInfo { bind: Some(Bind::default()) },
        ],
    }
}

fn active(driver: &PinnacleDriver, output: usize) -> Vec<u32> {
    driver.get_navigation_state().unwrap()[output].1.active_ids().collect()
}

#[test]
fn constructing_a_driver_never_connects_and_a_missing_socket_fails_in_time() {
    let driver = PinnacleDriver::new("/nonexistent/pinnacle.sock".into());
    assert!(driver.jobs.lock().unwrap().is_none(), "no thread before first use");
    assert!(driver.cycle_layout("DP-1").is_err() && driver.dispatch_raw("quit", &[]).is_err());
    assert!(driver.sync_managed_config(&Default::default(), None).is_err(), "nothing is written for Pinnacle");
    assert!(driver.jobs.lock().unwrap().is_none());
    let start = std::time::Instant::now();
    assert!(driver.get_navigation_state().is_err());
    assert!(start.elapsed() < crate::REQUEST_TIMEOUT, "a refused connection is known at once");
}

#[test]
fn the_first_state_is_whole_and_later_queries_make_no_requests() {
    let fake = Fake::start(fixture());
    let driver = PinnacleDriver::new(fake.socket());
    assert_eq!(driver.get_navigation_state().unwrap(), fixture().navigation());
    assert_eq!(driver.get_monitors().unwrap(), fixture().monitors());
    fake.quiet();
    let asked = fake.shared.asked.load(Ordering::Relaxed);
    for _ in 0..20 {
        driver.get_navigation_state().unwrap();
        driver.get_monitors().unwrap();
    }
    std::thread::sleep(SETTLE * 4);
    assert_eq!(fake.shared.asked.load(Ordering::Relaxed), asked, "nothing polls");
    // A window's tag changes without a signal: the list reads it.
    fake.shared.state.lock().unwrap().windows.get_mut(&3).unwrap().tags = vec![20];
    assert_eq!(driver.get_all_clients().unwrap()[1].tags, [1]);
}

/// The bar subscribes and asks for the tags in the same moment: the answer
/// waits for the state that is on its way.
#[test]
fn a_query_waits_for_the_first_state_another_call_asked_for() {
    let fake = Fake::with(fixture(), 1000, Duration::from_millis(200), "");
    let driver = PinnacleDriver::new(fake.socket());
    let _events = driver.subscribe_events();
    assert_eq!(driver.get_navigation_state().unwrap(), fixture().navigation());
}

/// Pinnacle stops answering while no further request fits on the
/// connection: the driver gives up on it and connects again.
#[test]
fn a_connection_without_room_for_a_request_is_given_up() {
    let fake = Fake::with(fixture(), 14, Duration::ZERO, "TagService");
    let driver = PinnacleDriver::new(fake.socket());
    let start = std::time::Instant::now();
    assert!(driver.get_navigation_state().is_err());
    assert!(start.elapsed() < crate::REQUEST_TIMEOUT * 2, "the driver itself gave up: {:?}", start.elapsed());
    assert!(driver.shared.live().failures > 0);
}

/// Pinnacle hangs: only the call that made the first connection waits for
/// it. While the driver tries again, every other answer comes at once.
#[test]
fn nobody_waits_for_a_pinnacle_that_hangs() {
    let fake = Fake::with(fixture(), 1000, Duration::ZERO, "TagService");
    let driver = PinnacleDriver::new(fake.socket());
    assert!(driver.get_navigation_state().is_err());
    let asked = fake.shared.asked.load(Ordering::Relaxed);
    let mut slowest = Duration::ZERO;
    // The next connection is made and hangs in its turn.
    assert!(until(|| {
        let start = std::time::Instant::now();
        assert!(driver.get_navigation_state().is_err());
        slowest = slowest.max(start.elapsed());
        fake.shared.asked.load(Ordering::Relaxed) > asked
    }));
    for _ in 0..5 {
        let start = std::time::Instant::now();
        assert!(driver.get_monitors().is_err());
        slowest = slowest.max(start.elapsed());
    }
    assert!(slowest < FIRST_STATE / 4, "{slowest:?}");
}

/// Pinnacle sends no signal when a tag moves to another output, so every
/// refresh reads which output has which tags.
#[test]
fn a_tag_moved_to_another_output_shows_after_the_next_signal() {
    let fake = Fake::start(fixture());
    let driver = PinnacleDriver::new(fake.socket());
    let _events = driver.subscribe_events();
    fake.quiet();
    let moved = {
        let mut state = fake.shared.state.lock().unwrap();
        let tag = state.outputs[0].tags.pop().unwrap();
        state.outputs[1].tags.push(tag);
        state.clone()
    };
    assert_ne!(driver.get_navigation_state().unwrap(), moved.navigation());
    fake.signal("WindowFocused", &Id { id: 0 });
    assert!(until(|| driver.get_navigation_state().unwrap() == moved.navigation()));
}

#[test]
fn signals_reach_the_bar_and_a_title_asks_for_nothing() {
    let fake = Fake::start(fixture());
    let driver = PinnacleDriver::new(fake.socket());
    let events = driver.subscribe_events();
    fake.quiet();
    while events.try_recv().is_ok() {}
    let asked = fake.shared.asked.load(Ordering::Relaxed);
    fake.signal("WindowTitleChanged", &TitleSignal { id: 0, title: "vim".into() });
    assert!(until(|| matches!(events.try_recv(), Ok(CompositorEvent::Clients(c)) if c[0].title == "vim")));
    std::thread::sleep(SETTLE * 3);
    assert_eq!(fake.shared.asked.load(Ordering::Relaxed), asked);
    // A switch arrives as two signals and shows before the refresh.
    {
        let mut state = fake.shared.state.lock().unwrap();
        state.tags.get_mut(&1).unwrap().active = false;
        state.tags.get_mut(&5).unwrap().active = true;
    }
    fake.signal("TagActive", &IdSignal { id: 1, value: 0 });
    fake.signal("TagActive", &IdSignal { id: 5, value: 1 });
    assert!(until(|| active(&driver, 0) == [6, 11]));
    // A tag added by the config is read with its name.
    {
        let mut state = fake.shared.state.lock().unwrap();
        state.outputs[1].tags.push(30);
        state.tags.insert(30, Tag { name: "mail".into(), active: false });
    }
    fake.signal("TagCreated", &IdSignal { id: 30, value: 0 });
    assert!(until(|| matches!(&driver.get_navigation_state().unwrap()[1].1, NavigationModel::BitmaskTags { tags, .. } if tags.len() == 3 && tags[2].name == "mail")));
    fake.shared.state.lock().unwrap().windows.remove(&0);
    fake.signal("WindowDestroyed", &TitleSignal { id: 0, title: "vim".into() });
    assert!(until(|| driver.query(State::clients).unwrap().iter().all(|c| c.id != 0)));
}

#[test]
fn clicks_become_the_requests_for_that_outputs_tag() {
    let fake = Fake::start(fixture());
    let driver = PinnacleDriver::new(fake.socket());
    driver.get_navigation_state().unwrap();
    driver.select_primary("DP-2", 1).unwrap();
    driver.toggle_secondary("DP-1", 12).unwrap();
    driver.move_client_to(Some(3), 1).unwrap();
    driver.toggle_client_tag(None, 3).unwrap();
    driver.switch_keyboard_layout().unwrap();
    // A tag that isn't there is refused without stopping anything.
    driver.select_primary("DP-2", 9).unwrap();
    driver.reload_config().unwrap();
    assert!(until(|| fake.shared.actions.lock().unwrap().len() == 6));
    let actions: BTreeMap<String, Vec<u8>> = fake.shared.actions.lock().unwrap().iter().cloned().collect();
    assert_eq!(Id::decode(&actions["SwitchTo"][..]).unwrap().id, 20);
    assert_eq!(SetTagActive::decode(&actions["SetActive"][..]).unwrap(), SetTagActive { tag: 11, value: TOGGLE });
    assert_eq!(WindowTag::decode(&actions["MoveToTag"][..]).unwrap(), WindowTag { window: 3, tag: 20, value: 0 });
    assert_eq!(WindowTag::decode(&actions["SetTag"][..]).unwrap(), WindowTag { window: 0, tag: 2, value: TOGGLE });
    assert_eq!(actions["SwitchXkbLayout"], [0x0a, 0]);
    assert!(actions.contains_key("ReloadConfig"));
    // The moved window's new tag is read back without a signal.
    assert!(until(|| driver.query(State::clients).unwrap()[1].tags == [1]));
}

#[test]
fn only_attempts_without_a_state_wait_longer_each_time() {
    let mut delay = FIRST_DELAY;
    let mut after = |published| {
        let pause;
        (pause, delay) = pauses(delay, published);
        pause
    };
    assert_eq!([after(false), after(false), after(false)], [FIRST_DELAY, FIRST_DELAY * 2, FIRST_DELAY * 4]);
    for _ in 0..20 {
        assert!(after(false) <= MAX_RECONNECT_DELAY);
    }
    assert_eq!(after(false), MAX_RECONNECT_DELAY);
    assert_eq!([after(true), after(true), after(true)], [FIRST_DELAY; 3]);
    assert_eq!([after(false), after(false)], [FIRST_DELAY * 2, FIRST_DELAY * 4]);
}

/// Reloading the config over and over, as while writing it, never makes the
/// bar wait longer than the first time.
#[test]
fn quick_config_reloads_are_each_followed_at_once() {
    const RELOADS: u32 = 6;
    let fake = Fake::start(fixture());
    let driver = PinnacleDriver::new(fake.socket());
    assert!(driver.get_navigation_state().is_ok());
    let started = std::time::Instant::now();
    for _ in 0..RELOADS {
        assert!(until(|| fake.shared.streams.load(Ordering::SeqCst) == 13));
        let failures = driver.shared.live().failures;
        fake.shared.signals.send(("TagRemoved", b"end".to_vec())).unwrap();
        assert!(until(|| {
            let live = driver.shared.live();
            live.failures > failures && live.ready
        }));
    }
    // Doubling pauses would add up to 63 times the first one.
    assert!(started.elapsed() < FIRST_DELAY * RELOADS * 4, "{:?}", started.elapsed());
}

#[test]
fn a_config_reload_and_a_restart_are_followed_and_dropping_ends_everything() {
    let mut fake = Fake::start(fixture());
    let driver = PinnacleDriver::new(fake.socket());
    let events = driver.subscribe_events();
    fake.quiet();
    // The reload renumbers the tags and ends the streams.
    {
        let mut state = fake.shared.state.lock().unwrap();
        state.outputs[1].tags = vec![40, 41];
        state.tags.insert(40, Tag { name: "chat".into(), active: true });
        state.tags.insert(41, Tag { name: "2".into(), active: false });
    }
    fake.shared.signals.send(("TagRemoved", b"end".to_vec())).unwrap();
    assert!(until(|| {
        while events.try_recv().is_ok() {}
        driver.get_navigation_state().is_ok_and(|nav| matches!(&nav[1].1, NavigationModel::BitmaskTags { tags, .. } if tags[0].name == "chat"))
    }));
    fake.stop();
    assert!(until(|| driver.get_navigation_state().is_err()), "a lost compositor is not shown as running");
    fake.serve();
    assert!(until(|| {
        while events.try_recv().is_ok() {}
        driver.get_navigation_state().is_ok()
    }));
    fake.quiet();
    let shared = Arc::downgrade(&driver.shared);
    drop(driver);
    assert!(until(|| shared.strong_count() == 0), "the thread ended");
    assert!(until(|| fake.shared.streams.load(Ordering::SeqCst) == 0), "and its connection");
}

#[test]
fn shortcuts_come_with_the_configs_own_words() {
    let fake = Fake::start(fixture());
    let driver = PinnacleDriver::new(fake.socket());
    let binds = driver.live_binds().unwrap();
    assert_eq!(binds.len(), 2, "a layer's own and a mouse button's are left out: {binds:?}");
    assert_eq!((binds[0].chord.as_str(), binds[0].description.as_str(), binds[0].group.as_str()), (mandara_config::compositor::chord(["super"].into_iter(), "Return").as_str(), "Spawn a terminal", "Process"));
    assert_eq!(binds[1].description, "Quit the compositor");
}

/// Runs against a real Pinnacle in an isolated container (its own
/// `XDG_RUNTIME_DIR` with the marker file) with two windows whose app ids
/// are `one` and `two`, `one` focused last.
#[test]
#[ignore = "requires an isolated Pinnacle and its marker"]
fn real_pinnacle_switches_composes_and_moves() {
    let runtime = std::env::var_os("XDG_RUNTIME_DIR").map(PathBuf::from).unwrap();
    assert!(runtime.starts_with("/tmp") || runtime.starts_with("/var/tmp"), "not the desktop's runtime directory");
    assert_eq!(std::fs::read_to_string(runtime.join(".mandara-pinnacle-test")).unwrap().trim(), "mandara isolated pinnacle test");
    assert_eq!(crate::detect(), Some(CompositorKind::Pinnacle), "the display's owner names it");
    let driver = PinnacleDriver::from_env().unwrap();
    let nav = driver.get_navigation_state().unwrap();
    eprintln!("navigation: {nav:#?}\nmonitors: {:#?}", driver.get_monitors().unwrap());
    let monitor = nav[0].0.clone();
    let NavigationModel::BitmaskTags { tags, .. } = &nav[0].1 else { panic!("tags expected") };
    assert!(tags.len() >= 4, "{tags:?}");
    let events = driver.subscribe_events();
    let find = |app: &str| driver.query(State::clients).unwrap().into_iter().find(|c| c.app_id == app);
    let settled = |done: &dyn Fn() -> bool| until(|| {
        while events.try_recv().is_ok() {}
        done()
    });
    assert!(settled(&|| find("one").is_some() && find("two").is_some()), "{:#?}", driver.get_all_clients());
    eprintln!("clients: {:#?}", driver.get_all_clients().unwrap());
    let one = find("one").unwrap();
    assert_eq!(one.monitor, monitor);
    assert!(one.geometry.is_some_and(|(_, _, w, h)| w > 0 && h > 0));
    // One tag, then two at once, then one again.
    driver.select_primary(&monitor, 2).unwrap();
    assert!(settled(&|| active(&driver, 0) == [2]), "{:?}", active(&driver, 0));
    driver.toggle_secondary(&monitor, 4).unwrap();
    assert!(settled(&|| active(&driver, 0) == [2, 4]), "{:?}", active(&driver, 0));
    driver.toggle_secondary(&monitor, 2).unwrap();
    assert!(settled(&|| active(&driver, 0) == [4]), "{:?}", active(&driver, 0));
    // A window to another tag, then on two.
    driver.move_client_to(Some(one.id), 3).unwrap();
    assert!(settled(&|| find("one").is_some_and(|c| c.tags == [3])), "{:#?}", find("one"));
    driver.toggle_client_tag(Some(one.id), 4).unwrap();
    assert!(settled(&|| find("one").is_some_and(|c| c.tags == [3, 4])), "{:#?}", find("one"));
    let counted = |id: u32| matches!(&driver.get_navigation_state().unwrap()[0].1, NavigationModel::BitmaskTags { tags, .. } if tags[id as usize - 1].occupied);
    assert!(counted(3) && counted(4) && !counted(2));
    assert!(!driver.live_binds().unwrap().is_empty(), "the default config has shortcuts");
    eprintln!("binds: {:#?}", driver.live_binds().unwrap());
    // Pinnacle takes the request itself, not just the queue.
    tokio::runtime::Builder::new_current_thread().enable_all().build().unwrap().block_on(async {
        let mut tasks = JoinSet::new();
        let client = Client::connect(&driver.shared.socket, &mut tasks).await.unwrap();
        act(&client, &State::default(), Job::NextLayout).await.unwrap();
        assert!(act(&client, &State::default(), Job::Switch { monitor: String::new(), number: 1 }).await.is_err());
        assert!(client.call::<Empty>(&path(INPUT, "NoSuchRequest"), &Empty {}).await.is_err(), "an unknown request is an error, not silence");
    });
    // Reloading the config ends every stream; the tags come back.
    let connections = driver.shared.live().failures;
    driver.reload_config().unwrap();
    assert!(settled(&|| driver.shared.live().failures != connections), "the reload ends the streams");
    assert!(settled(&|| driver.get_navigation_state().is_ok_and(|nav| matches!(&nav[0].1, NavigationModel::BitmaskTags { tags: now, .. } if now.len() == tags.len() && now[0].active))), "the config starts on its first tag");
    driver.select_primary(&monitor, 3).unwrap();
    assert!(settled(&|| driver.get_navigation_state().is_ok_and(|nav| nav[0].1.active_ids().collect::<Vec<_>>() == [3])), "tags answer after the reload: {:#?}", driver.get_navigation_state());
}

/// Runs against an isolated Pinnacle with two outputs. Its nested session
/// has one, so this takes a build with Pinnacle's own test backend
/// (`--features testing`) that adds two; the windows are as above.
#[test]
#[ignore = "requires an isolated Pinnacle with two outputs and its marker"]
fn two_real_outputs_keep_their_own_tags() {
    let runtime = std::env::var_os("XDG_RUNTIME_DIR").map(PathBuf::from).unwrap();
    assert!(runtime.starts_with("/tmp") || runtime.starts_with("/var/tmp"), "not the desktop's runtime directory");
    assert_eq!(std::fs::read_to_string(runtime.join(".mandara-pinnacle-test")).unwrap().trim(), "mandara isolated pinnacle test");
    let driver = PinnacleDriver::from_env().unwrap();
    let events = driver.subscribe_events();
    let settled = |done: &dyn Fn() -> bool| until(|| {
        while events.try_recv().is_ok() {}
        done()
    });
    let nav = driver.get_navigation_state().unwrap();
    eprintln!("navigation: {nav:#?}\nmonitors: {:#?}", driver.get_monitors().unwrap());
    let [(left, _), (right, _)] = &nav[..] else { panic!("two outputs expected") };
    assert_ne!(left, right);
    for (name, model) in &nav {
        let NavigationModel::BitmaskTags { tags, .. } = model else { panic!("tags expected") };
        assert!(tags.len() >= 4 && tags.iter().zip(1..).all(|(tag, id)| tag.id == id), "{name} counts its own tags: {tags:?}");
    }
    let monitors = driver.get_monitors().unwrap();
    assert_eq!(monitors.len(), 2, "{monitors:#?}");
    driver.select_primary(left, 2).unwrap();
    driver.select_primary(right, 1).unwrap();
    assert!(settled(&|| active(&driver, 0) == [2] && active(&driver, 1) == [1]));
    driver.toggle_secondary(right, 3).unwrap();
    assert!(settled(&|| active(&driver, 1) == [1, 3]));
    assert_eq!(active(&driver, 0), [2], "the other output's tags stay");
    driver.select_primary(left, 4).unwrap();
    assert!(settled(&|| active(&driver, 0) == [4]));
    assert_eq!(active(&driver, 1), [1, 3]);
    // A window stays on its output when it goes to another tag there.
    let find = || driver.query(State::clients).unwrap().into_iter().find(|c| c.app_id == "one");
    assert!(settled(&|| find().is_some()), "{:#?}", driver.get_all_clients());
    let one = find().unwrap();
    driver.move_client_to(Some(one.id), 2).unwrap();
    assert!(settled(&|| find().is_some_and(|c| c.tags == [2])), "{:#?}", find());
    assert_eq!(find().unwrap().monitor, one.monitor);
    eprintln!("clients: {:#?}", driver.get_all_clients().unwrap());
}
