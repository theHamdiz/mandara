//! The equalizer's thread logic with a fake process and a fake sound
//! server.

use std::cell::RefCell;
use std::rc::Rc;

use super::route::Sink;
use super::supervisor::tests::{Fake, Log, supervisor};
use super::*;

/// A sound server whose equalizer sink exists while a fake process runs.
struct FakeAudio {
    log: Rc<RefCell<Log>>,
    default: Option<String>,
    sinks: Vec<Sink>,
    server: bool,
    /// The sink shows up once its process runs.
    sink_appears: bool,
    live_ok: bool,
    /// `(sink, processes alive at the time)` per default change.
    defaults: Vec<(String, usize)>,
    live: Vec<(u32, String)>,
    /// Apps playing to the equalizer, and the naps they take to follow
    /// the default elsewhere (`None`: they never do).
    on_eq: usize,
    leave_after: Option<usize>,
    naps: usize,
    /// How often the server was asked.
    snapshots: usize,
}

impl FakeAudio {
    fn new(log: Rc<RefCell<Log>>) -> Self {
        let sinks = vec![device("speakers", 1000), device("hdmi", 500)];
        Self { log, default: Some("speakers".into()), sinks, server: true, sink_appears: true, live_ok: true, defaults: Vec::new(), live: Vec::new(), on_eq: 0, leave_after: Some(0), naps: 0, snapshots: 0 }
    }

    fn eq_up(&self) -> bool {
        self.sink_appears && self.log.borrow().alive() > 0
    }
}

fn device(name: &str, priority: i64) -> Sink {
    Sink { name: name.into(), description: format!("{name} (desc)"), priority, ..Default::default() }
}

impl Audio for &mut FakeAudio {
    fn snapshot(&mut self) -> Result<Snapshot, String> {
        self.snapshots += 1;
        if !self.server {
            return Err("connection refused".into());
        }
        let mut sinks = self.sinks.clone();
        if self.eq_up() {
            sinks.push(Sink { name: conf::SINK_NAME.into(), equalizer: true, object_id: Some(55), ..Default::default() });
        }
        // A default that's gone falls back, as the server does.
        let default = self.default.clone().filter(|d| sinks.iter().any(|s| s.name == *d)).or_else(|| sinks.iter().find(|s| !s.equalizer).map(|s| s.name.clone()));
        Ok(Snapshot { default, sinks })
    }

    fn set_default(&mut self, sink: &str) -> Result<(), String> {
        if sink == conf::SINK_NAME && !self.eq_up() {
            return Err("no such sink".into());
        }
        self.default = Some(sink.into());
        let alive = self.log.borrow().alive();
        self.defaults.push((sink.into(), alive));
        Ok(())
    }

    fn set_live(&mut self, node: u32, params: &str) -> bool {
        self.live.push((node, params.into()));
        self.live_ok
    }

    fn streams_on_equalizer(&mut self) -> Result<usize, String> {
        let moved = self.default.as_deref() != Some(conf::SINK_NAME) && self.leave_after.is_some_and(|n| self.naps >= n);
        Ok(if moved || !self.eq_up() { 0 } else { self.on_eq })
    }

    fn nap(&mut self, _d: Duration) {
        assert!(self.log.borrow().alive() > 0, "waits only while the process still runs");
        self.naps += 1;
    }
}

fn settings() -> EqualizerSettings {
    EqualizerSettings { on: true, ..Default::default() }
}

/// Runs `f` with a worker over a fake process and `audio`.
fn with_worker(dir: &Path, audio: &mut FakeAudio, settings: EqualizerSettings, f: impl FnOnce(&mut Worker<Fake, &mut FakeAudio>, Rc<RefCell<Log>>)) {
    let (sup, log) = supervisor(dir);
    audio.log = log.clone();
    let mut w = Worker::new(sup, audio, settings);
    f(&mut w, log);
}

#[test]
fn turning_on_routes_the_default_through_the_equalizer_and_off_gives_it_back() {
    let dir = tempfile::tempdir().unwrap();
    let mut audio = FakeAudio::new(Rc::default());
    let now = Instant::now();
    let mut ev = Vec::new();
    with_worker(dir.path(), &mut audio, settings(), |w, log| {
        w.reconcile(now, &mut ev);
        assert_eq!(ev, vec![Event::Started(1001)]);
        let conf = std::fs::read_to_string(&w.sup.files().conf).unwrap();
        assert!(conf.contains("target.object = \"speakers\""), "plays to the default device");
        // The sink appeared (a server change): the default moves to it.
        w.reconcile(now, &mut ev);
        assert_eq!(w.audio.default.as_deref(), Some(conf::SINK_NAME));
        assert_eq!(w.sup.restore(), Some("speakers"));
        assert!(w.status().running);
        assert_eq!((w.status().target.as_deref(), w.status().target_name.as_deref()), (Some("speakers"), Some("speakers (desc)")));
        // Settled: nothing more happens.
        ev.clear();
        w.reconcile(now, &mut ev);
        assert!(ev.is_empty() && w.audio.defaults.len() == 1);
        // Off: the default goes back while the process still runs, then it ends.
        w.stop(&mut ev);
        assert_eq!(w.audio.defaults.last(), Some(&("speakers".to_string(), 1)), "given back before the process ends");
        assert_eq!(log.borrow().alive(), 0);
        assert!(!w.sup.files().conf.exists() && !w.sup.files().state.exists());
        assert_eq!(*w.status(), Status::default());
        assert_eq!(w.audio.naps, 0, "nothing played: no wait");
    });
}

/// Ending the sink while apps still play to it makes the session manager
/// pause them, so off waits for them to follow the default away, briefly.
#[test]
fn off_waits_for_apps_to_leave_before_the_process_ends() {
    let dir = tempfile::tempdir().unwrap();
    let now = Instant::now();
    for (leave_after, naps) in [(Some(3), 3), (None, (HANDOVER_WAIT.as_millis() / HANDOVER_POLL.as_millis()) as usize)] {
        let mut audio = FakeAudio::new(Rc::default());
        audio.on_eq = 2;
        audio.leave_after = leave_after;
        let mut ev = Vec::new();
        with_worker(dir.path(), &mut audio, settings(), |w, log| {
            w.reconcile(now, &mut ev);
            w.reconcile(now, &mut ev);
            assert_eq!(w.audio.default.as_deref(), Some(conf::SINK_NAME));
            w.stop(&mut ev);
            assert_eq!(w.audio.naps, naps, "{leave_after:?}: waits until they leave, at most HANDOVER_WAIT");
            assert_eq!(log.borrow().alive(), 0);
        });
    }
}

#[test]
fn band_changes_are_live_and_fall_back_to_a_restart() {
    let dir = tempfile::tempdir().unwrap();
    let mut audio = FakeAudio::new(Rc::default());
    let now = Instant::now();
    let mut ev = Vec::new();
    with_worker(dir.path(), &mut audio, settings(), |w, log| {
        w.reconcile(now, &mut ev);
        w.reconcile(now, &mut ev);
        w.settings.set_band(None, 0, 6.0).unwrap();
        ev.clear();
        w.reconcile(now, &mut ev);
        assert!(ev.is_empty(), "no restart: {ev:?}");
        let (node, params) = w.audio.live.last().cloned().unwrap();
        assert_eq!(node, 55);
        assert!(params.contains("\"b1:Gain\" 6.0") && params.contains("\"pre:Gain\" -6.0"), "{params}");
        assert_eq!(log.borrow().spawned.len(), 1);
        // pw-cli can't: the process restarts with the new values.
        w.audio.live_ok = false;
        w.settings.set_band(None, 1, 3.0).unwrap();
        w.reconcile(now, &mut ev);
        assert_eq!(ev, vec![Event::Stopped, Event::Started(1002)]);
        assert_eq!(log.borrow().alive(), 1, "never two");
        assert!(std::fs::read_to_string(&w.sup.files().conf).unwrap().contains("name = b2 label = bq_peaking control = { \"Freq\" = 62.0 \"Q\" = 1.410 \"Gain\" = 3.0 }"));
    });
}

#[test]
fn each_output_gets_its_own_preset() {
    let dir = tempfile::tempdir().unwrap();
    let mut audio = FakeAudio::new(Rc::default());
    let now = Instant::now();
    let mut ev = Vec::new();
    let mut s = settings();
    s.set_device("hdmi", Some("bass-boost")).unwrap();
    with_worker(dir.path(), &mut audio, s, |w, log| {
        w.reconcile(now, &mut ev);
        w.reconcile(now, &mut ev);
        assert!(std::fs::read_to_string(&w.sup.files().conf).unwrap().contains("\"Gain\" = 0.0 } }"), "speakers: flat");
        // You choose HDMI in the audio panel: the default moves to it.
        w.audio.default = Some("hdmi".into());
        ev.clear();
        w.reconcile(now, &mut ev);
        assert_eq!(ev, vec![Event::Stopped, Event::Started(1002)], "a new device restarts");
        let conf = std::fs::read_to_string(&w.sup.files().conf).unwrap();
        assert!(conf.contains("target.object = \"hdmi\"") && conf.contains("name = b1 label = bq_lowshelf control = { \"Freq\" = 31.0 \"Q\" = 0.707 \"Gain\" = 6.0 }"), "HDMI's own preset:\n{conf}");
        assert_eq!(w.audio.default.as_deref(), Some("hdmi"), "not taken before the new sink exists");
        w.reconcile(now, &mut ev);
        assert_eq!(w.audio.default.as_deref(), Some(conf::SINK_NAME));
        assert_eq!(w.sup.restore(), Some("hdmi"), "off goes back to your latest choice");
        assert_eq!(log.borrow().alive(), 1);
    });
}

#[test]
fn an_unplugged_device_hands_over_and_no_output_stops() {
    let dir = tempfile::tempdir().unwrap();
    let mut audio = FakeAudio::new(Rc::default());
    let now = Instant::now();
    let mut ev = Vec::new();
    with_worker(dir.path(), &mut audio, settings(), |w, log| {
        w.audio.default = Some("hdmi".into());
        w.reconcile(now, &mut ev);
        w.reconcile(now, &mut ev);
        w.audio.sinks.retain(|s| s.name != "hdmi");
        w.reconcile(now, &mut ev);
        assert_eq!(w.status().target.as_deref(), Some("speakers"));
        w.audio.sinks.clear();
        ev.clear();
        w.reconcile(now, &mut ev);
        assert_eq!(ev, vec![Event::Stopped]);
        assert_eq!(w.status().problem, Some(Problem::NoOutput));
        assert_eq!(log.borrow().alive(), 0);
        w.audio.sinks.push(device("usb", 1));
        w.reconcile(now, &mut ev);
        assert_eq!(log.borrow().alive(), 1, "a new output starts it again");
    });
}

#[test]
fn no_sound_server_starts_nothing() {
    let dir = tempfile::tempdir().unwrap();
    let mut audio = FakeAudio::new(Rc::default());
    audio.server = false;
    let mut ev = Vec::new();
    with_worker(dir.path(), &mut audio, settings(), |w, log| {
        w.reconcile(Instant::now(), &mut ev);
        assert!(matches!(w.status().problem, Some(Problem::NoServer(_))));
        assert!(log.borrow().spawned.is_empty() && ev.is_empty());
    });
}

#[test]
fn a_process_whose_sink_never_appears_is_retried() {
    let dir = tempfile::tempdir().unwrap();
    let mut audio = FakeAudio::new(Rc::default());
    audio.sink_appears = false;
    let now = Instant::now();
    let mut ev = Vec::new();
    with_worker(dir.path(), &mut audio, settings(), |w, log| {
        w.reconcile(now, &mut ev);
        ev.clear();
        w.reconcile(now + SINK_TIMEOUT / 2, &mut ev);
        assert!(ev.is_empty(), "give it time");
        w.reconcile(now + SINK_TIMEOUT, &mut ev);
        assert!(matches!(&ev[..], [Event::Died { .. }]), "{ev:?}");
        w.note(&ev);
        assert!(matches!(w.status().problem, Some(Problem::Retrying(_))));
        assert_eq!(log.borrow().alive(), 0);
        assert!(!w.status().running);
    });
}

#[test]
fn a_crash_left_default_is_given_back() {
    let dir = tempfile::tempdir().unwrap();
    let mut audio = FakeAudio::new(Rc::default());
    audio.default = Some("hdmi".into());
    with_worker(dir.path(), &mut audio, settings(), |w, log| {
        supervisor::write_atomic(&w.sup.files().state, r#"{"pid":31337,"restore":"speakers"}"#).unwrap();
        log.borrow_mut().ours.push(31337);
        w.clean_stale();
        assert_eq!(log.borrow().killed, vec![31337]);
        assert_eq!(w.audio.default.as_deref(), Some("speakers"));
        assert!(!w.sup.files().state.exists());
    });
}

#[test]
fn nothing_to_clean_is_only_a_file_check() {
    let dir = tempfile::tempdir().unwrap();
    // No files: returns without starting anything (no thread to wait for).
    clean_after_crash_in(&Files::in_dir(dir.path()));
    assert_eq!(std::fs::read_dir(dir.path()).unwrap().count(), 0);
}

#[test]
fn the_loop_fails_a_process_whose_sink_never_appears_without_any_server_event() {
    let dir = tempfile::tempdir().unwrap();
    let mut audio = FakeAudio::new(Rc::default());
    audio.sink_appears = false;
    let now = Instant::now();
    let mut ev = Vec::new();
    with_worker(dir.path(), &mut audio, settings(), |w, log| {
        w.step(now, true, &mut ev);
        assert_eq!(ev, vec![Event::Started(1001)]);
        // Only the timer wakes the loop from now on: no message, no event.
        ev.clear();
        w.step(now + CHECK_EVERY, false, &mut ev);
        assert!(ev.is_empty(), "give it time");
        w.step(now + SINK_TIMEOUT, false, &mut ev);
        assert!(matches!(&ev[..], [Event::Died { .. }]), "{ev:?}");
        assert!(matches!(w.status().problem, Some(Problem::Retrying(_))));
        assert_eq!(log.borrow().alive(), 0);
    });
}

#[test]
fn the_loop_picks_up_a_sink_that_came_before_the_mixer_watch_and_then_rests() {
    let dir = tempfile::tempdir().unwrap();
    let mut audio = FakeAudio::new(Rc::default());
    let now = Instant::now();
    let mut ev = Vec::new();
    with_worker(dir.path(), &mut audio, settings(), |w, _| {
        w.step(now, true, &mut ev);
        assert!(!w.status().running, "its sink isn't there yet");
        // The sink's arrival was missed: the next tick still takes the default.
        ev.clear();
        w.step(now + CHECK_EVERY, false, &mut ev);
        assert!(w.status().running);
        assert_eq!(w.audio.default.as_deref(), Some(conf::SINK_NAME));
        // Settled, a tick doesn't even ask the server.
        let asked = w.audio.snapshots;
        w.step(now + CHECK_EVERY * 2, false, &mut ev);
        assert_eq!(w.audio.snapshots, asked);
    });
}

#[test]
fn on_off_on_never_runs_two_equalizers_on_the_same_files() {
    static FILES: Mutex<()> = Mutex::new(());
    let order = Arc::new(Mutex::new(Vec::new()));
    let (started_tx, started) = mpsc::channel();
    let until_stopped = |rx: &mpsc::Receiver<Msg>| while !matches!(rx.recv(), Ok(Msg::Stop) | Err(_)) {};
    // On.
    let first = {
        let order = order.clone();
        Equalizer::spawn(&FILES, move |rx, _| {
            order.lock().unwrap().push("first runs");
            started_tx.send(()).unwrap();
            until_stopped(&rx);
            // Handing the apps' sound over takes up to a second.
            std::thread::sleep(HANDOVER_WAIT);
            order.lock().unwrap().push("first ended");
        })
        .unwrap()
    };
    started.recv().unwrap();
    // Off: returns at once, the hand-over goes on on the worker's thread.
    let asked = Instant::now();
    first.stop(None);
    assert!(asked.elapsed() < HANDOVER_WAIT / 2, "off never waits on the caller's thread for the hand-over");
    // On again, right away.
    let second = {
        let order = order.clone();
        Equalizer::spawn(&FILES, move |rx, _| {
            order.lock().unwrap().push("second runs");
            until_stopped(&rx);
        })
        .unwrap()
    };
    second.stop(Some(Duration::from_secs(5)));
    assert_eq!(*order.lock().unwrap(), ["first runs", "first ended", "second runs"]);
}

#[test]
fn an_equalizer_stopped_before_its_turn_starts_nothing() {
    let (tx, rx) = mpsc::channel();
    tx.send(Msg::Settings(Box::new(EqualizerSettings { preset: "night".into(), ..settings() }))).unwrap();
    assert_eq!(asked_while_waiting(&rx, settings()).map(|s| s.preset), Some("night".to_string()), "the latest settings count");
    tx.send(Msg::Changed).unwrap();
    tx.send(Msg::Stop).unwrap();
    assert!(asked_while_waiting(&rx, settings()).is_none());
}
