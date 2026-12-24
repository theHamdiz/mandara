use std::sync::atomic::AtomicUsize;

use mandara_config::outputs::DisplaysConfig;

use super::*;
use crate::outputs::tests::head;

/// Longer than any test runs.
const LONG: Duration = Duration::from_secs(600);
/// Far more than an event needs to arrive.
const ARRIVES_WITHIN: Duration = Duration::from_secs(20);

type OnChange = Box<dyn FnMut(Vec<Head>) + Send>;

/// Monitors that take whatever a compositor would.
#[derive(Default)]
struct Desk {
    heads: Mutex<Vec<Head>>,
    /// Arrangements still to refuse.
    refuse: AtomicUsize,
    /// Whether the monitors can't be followed.
    unwatchable: AtomicBool,
    watchers: Mutex<Vec<OnChange>>,
    /// Closes when a watcher is let go.
    watching: Mutex<Option<Receiver<()>>>,
}

impl Screens for Arc<Desk> {
    type Watch = Sender<()>;

    fn heads(&self) -> Result<Vec<Head>, String> {
        Ok(self.heads.lock().clone())
    }

    fn apply(&self, configs: &[OutputConfig]) -> Result<Vec<Head>, String> {
        let mut heads = self.heads.lock();
        let before = heads.clone();
        let planned = plan(&before, configs)?;
        if self.refuse.load(Ordering::SeqCst) > 0 {
            self.refuse.fetch_sub(1, Ordering::SeqCst);
            return Err("not now".into());
        }
        for (head, planned) in heads.iter_mut().zip(planned) {
            head.enabled = matches!(planned, Planned::Enable { .. });
            if let Planned::Enable { mode, scale, .. } = planned {
                head.scale = scale;
                if let PlannedMode::Listed(i) = mode {
                    head.current_mode = Some(i);
                }
            }
        }
        Ok(before)
    }

    fn watch(&self, mut on_change: OnChange) -> Result<Sender<()>, String> {
        if self.unwatchable.load(Ordering::SeqCst) {
            return Err("no".into());
        }
        let (guard, dropped) = async_channel::bounded(1);
        *self.watching.lock() = Some(dropped);
        let mut watchers = self.watchers.lock();
        on_change(self.heads.lock().clone());
        watchers.push(on_change);
        Ok(guard)
    }
}

/// A shell with saved profiles following a desk's monitors.
struct Rig {
    desk: Arc<Desk>,
    trials: &'static Trials<Arc<Desk>>,
    stop: Arc<AtomicBool>,
    applied: Receiver<String>,
    ends: Receiver<Ended>,
}

/// The next message, or `None` when the other end is gone.
fn next<T>(rx: &Receiver<T>) -> Option<T> {
    crate::runtime::block_on(crate::runtime::timeout(ARRIVES_WITHIN, rx.recv())).expect("nothing arrived").ok()
}

impl Rig {
    fn new(heads: Vec<Head>, profiles: Vec<DisplayProfile>) -> Self {
        let desk = Arc::new(Desk::default());
        *desk.heads.lock() = heads;
        let trials: &'static Trials<Arc<Desk>> = Box::leak(Box::new(Trials::new(desk.clone())));
        let (tx, rx) = async_channel::bounded(1);
        desk.watchers.lock().push(Box::new(move |heads| {
            let _ = tx.force_send(heads);
        }));
        let displays = DisplaysConfig { profiles, ..Default::default() };
        let stop = Arc::new(AtomicBool::new(false));
        let (done, applied) = async_channel::unbounded();
        let matching = move |connected: &BTreeSet<String>| displays.matching_profile(connected).cloned();
        crate::runtime::spawn("test-follow", trials.follow(rx, stop.clone(), matching, move |profile, _| {
            let _ = done.try_send(profile.name);
        }));
        Self { desk, trials, stop, applied, ends: trials.ends() }
    }

    /// The monitors are `heads` from now on.
    fn plug(&self, heads: Vec<Head>) {
        let mut watchers = self.desk.watchers.lock();
        *self.desk.heads.lock() = heads.clone();
        watchers.iter_mut().for_each(|w| w(heads.clone()));
    }

    /// The plugin is switched off: its watcher ends.
    fn switch_off(&self) {
        self.stop.store(true, Ordering::Release);
        drop(self.desk.watchers.lock().remove(0));
    }

    fn on(&self) -> Vec<(String, f64)> {
        self.desk.heads.lock().iter().filter(|h| h.enabled).map(|h| (h.name.clone(), h.scale)).collect()
    }

    fn generation(&self) -> u64 {
        self.trials.pending.lock().as_ref().expect("a pending trial").generation
    }

    /// The first profile applied from here on is the one for a monitor
    /// plugged in now: nothing else was still to come.
    fn nothing_was_applied(&self) {
        self.plug(vec![head("MARK-1")]);
        assert_eq!(next(&self.applied).as_deref(), Some("Marker"));
    }
}

fn off(name: &str) -> Head {
    Head { enabled: false, current_mode: None, scale: 0.0, ..head(name) }
}

fn scaled(name: &str, scale: f32) -> OutputConfig {
    OutputConfig { scale: Some(scale), ..head(name).to_config() }
}

fn profile(name: &str, outputs: Vec<OutputConfig>) -> DisplayProfile {
    DisplayProfile::new(name.into(), outputs)
}

/// Profiles for the laptop alone, docked, and for [`Rig::nothing_was_applied`].
fn profiles() -> Vec<DisplayProfile> {
    vec![
        profile("Laptop", vec![scaled("eDP-1", 1.25)]),
        profile("Docked", vec![scaled("DP-1", 1.75), OutputConfig { enabled: false, ..off("eDP-1").to_config() }]),
        profile("Marker", vec![scaled("MARK-1", 1.0)]),
    ]
}

/// A docked laptop with its panel off, trying the monitor at twice the size.
fn docked(profiles: Vec<DisplayProfile>) -> Rig {
    let rig = Rig::new(vec![head("DP-1"), off("eDP-1")], profiles);
    rig.trials.try_change(&[scaled("DP-1", 2.0)], LONG).unwrap();
    assert_eq!(rig.on(), [("DP-1".to_string(), 2.0)]);
    rig
}

#[test]
fn unplugging_the_tested_monitor_applies_the_profile_for_what_is_left() {
    let rig = docked(profiles());
    rig.plug(vec![off("eDP-1")]);
    assert!(!next(&rig.ends).unwrap().kept);
    assert_eq!(next(&rig.applied).as_deref(), Some("Laptop"));
    assert_eq!(rig.on(), [("eDP-1".to_string(), 1.25)]);
    assert!(rig.trials.remaining().is_none());
}

#[test]
fn unplugging_the_tested_monitor_without_a_profile_turns_the_laptop_panel_on() {
    let rig = docked(Vec::new());
    rig.plug(vec![off("HDMI-A-1"), off("eDP-1")]);
    assert!(!next(&rig.ends).unwrap().kept);
    assert_eq!(rig.on(), [("eDP-1".to_string(), 1.0)], "one display, the laptop's own");
    let heads = rig.desk.heads.lock();
    assert_eq!(heads[1].current().map(|m| (m.width, m.height, m.refresh_mhz)), Some((3840, 2160, 60_000)), "in the mode it prefers");
}

#[test]
fn switching_the_plugin_off_during_a_test_still_ends_it_with_a_display_on() {
    let rig = docked(profiles());
    rig.switch_off();
    rig.plug(vec![off("eDP-1")]);
    assert!(!next(&rig.ends).unwrap().kept);
    assert_eq!(rig.on(), [("eDP-1".to_string(), 1.0)]);
    assert_eq!(next(&rig.applied), None, "no profile, and the follower is gone");
}

#[test]
fn a_monitor_docked_during_the_countdown_gets_its_profile_once_that_ends() {
    for keep in [true, false] {
        let rig = Rig::new(vec![head("eDP-1")], profiles());
        rig.trials.try_change(&[scaled("eDP-1", 2.0)], LONG).unwrap();
        rig.plug(vec![head("DP-1"), Head { scale: 2.0, ..head("eDP-1") }]);
        assert!(rig.trials.remaining().is_some(), "the test goes on");
        if keep {
            assert!(rig.trials.confirm_and_snapshot().unwrap().is_some());
        } else {
            assert!(rig.trials.revert_now().unwrap());
        }
        assert_eq!(next(&rig.applied).as_deref(), Some("Docked"), "kept: {keep}");
        assert_eq!(rig.on(), [("DP-1".to_string(), 1.75)]);
    }
}

#[test]
fn a_kept_change_wins_over_the_profile_for_the_same_monitors() {
    let (alone, docked) = ([head("eDP-1")], [head("DP-1"), head("eDP-1")]);
    let after = |held: &[Head], kept, made_for: &[Head]| Held(Some(held.to_vec())).after(&Ended { kept, connected: identities(made_for) }).map(|h| h.len());
    assert_eq!(after(&docked, true, &docked), None, "one went and came back: the choice was made for these");
    assert_eq!(after(&docked, true, &alone), Some(2), "docked since");
    assert_eq!(after(&docked, false, &docked), Some(2), "undone: nobody chose this");
    assert_eq!(Held::default().after(&Ended { kept: false, connected: BTreeSet::new() }), None, "nothing came or went");
}

#[test]
fn an_arrangement_asked_for_during_a_test_replaces_it() {
    let rig = Rig::new(vec![head("eDP-1")], profiles());
    rig.trials.try_change(&[scaled("eDP-1", 2.0)], LONG).unwrap();
    let generation = rig.generation();
    *rig.desk.heads.lock() = vec![head("DP-1"), head("eDP-1")];
    rig.trials.apply_and_snapshot(&[scaled("DP-1", 1.0), scaled("eDP-1", 1.0)]).unwrap();
    assert_eq!(next(&rig.ends), Some(Ended { kept: true, connected: identities(&rig.desk.heads.lock()) }), "made for the monitors there now");
    assert_eq!(rig.trials.expire(generation, 1, true), Next::Done);
    assert_eq!(rig.on(), [("DP-1".to_string(), 1.0), ("eDP-1".to_string(), 1.0)], "the old countdown undoes nothing");
    rig.nothing_was_applied();
}

#[test]
fn giving_up_frees_the_profiles_and_leaves_a_display_on() {
    let rig = docked(profiles());
    let generation = rig.generation();
    // Gone without a word, and every attempt to undo the change is refused.
    *rig.desk.heads.lock() = vec![off("eDP-1")];
    rig.desk.refuse.store(MAX_REVERT_ATTEMPTS, Ordering::SeqCst);
    for attempt in 1..MAX_REVERT_ATTEMPTS {
        assert!(matches!(rig.trials.expire(generation, attempt, true), Next::Retry(_)));
        assert!(rig.trials.remaining().is_some(), "it can still be undone");
    }
    assert_eq!(rig.trials.expire(generation, MAX_REVERT_ATTEMPTS, true), Next::Done);
    assert!(!next(&rig.ends).unwrap().kept);
    assert!(rig.trials.remaining().is_none());
    assert_eq!(rig.on(), [("eDP-1".to_string(), 1.0)]);
    rig.plug(vec![head("DP-1"), head("eDP-1")]);
    assert_eq!(next(&rig.applied).as_deref(), Some("Docked"));
}

#[test]
fn nothing_late_restores_over_a_newer_arrangement() {
    let rig = Rig::new(vec![head("DP-1"), off("eDP-1")], Vec::new());
    rig.trials.try_change(&[scaled("DP-1", 2.0)], LONG).unwrap();
    let generation = rig.generation();
    *rig.desk.heads.lock() = vec![off("eDP-1")];
    // The monitors are still changing when the test ends.
    rig.desk.refuse.store(1, Ordering::SeqCst);
    let Next::RestoreLate { before, arrangements } = rig.trials.abandon(generation) else { panic!("refused, so still to restore") };
    assert!(rig.trials.remaining().is_none(), "profiles needn't wait for that");
    // Undisturbed, the next attempt turns the panel on.
    rig.desk.refuse.store(1, Ordering::SeqCst);
    assert!(rig.trials.restore_late(&before, arrangements, 2).is_some(), "refused again: later");
    assert_eq!(rig.trials.restore_late(&before, arrangements, 3), None);
    assert_eq!(rig.on(), [("eDP-1".to_string(), 1.0)]);
    // A newer arrangement stays, whichever attempt or timer is still due.
    rig.trials.apply_and_snapshot(&[scaled("eDP-1", 1.75)]).unwrap();
    assert_eq!(rig.trials.restore_late(&before, arrangements, 2), None);
    assert_eq!(rig.trials.expire(generation, 1, true), Next::Done);
    assert_eq!(rig.trials.abandon(generation), Next::Done);
    assert_eq!(rig.on(), [("eDP-1".to_string(), 1.75)]);
}

#[test]
fn with_every_monitor_gone_the_change_is_undone_when_one_returns() {
    let rig = Rig::new(vec![head("DP-1")], Vec::new());
    rig.trials.try_change(&[scaled("DP-1", 2.0)], LONG).unwrap();
    rig.plug(Vec::new());
    assert!(!rig.trials.cut_short(rig.generation(), &BTreeSet::new()));
    assert_eq!(rig.trials.expire(rig.generation(), 1, true), Next::AwaitMonitor);
    assert!(matches!(rig.trials.expire(rig.generation(), 1, false), Next::Retry(_)), "nobody would tell");
    assert!(rig.trials.revert_now().is_err() && rig.trials.remaining().is_some());

    let rig = Rig::new(vec![head("DP-1")], Vec::new());
    rig.trials.try_change(&[scaled("DP-1", 2.0)], Duration::from_millis(50)).unwrap();
    rig.plug(Vec::new());
    std::thread::sleep(Duration::from_millis(200));
    assert!(rig.trials.remaining().is_some(), "overdue, waiting for a monitor");
    rig.plug(vec![Head { scale: 2.0, ..head("DP-1") }]);
    assert!(!next(&rig.ends).unwrap().kept);
    assert_eq!(rig.on(), [("DP-1".to_string(), 1.5)]);
}

#[test]
fn only_a_monitor_the_change_shows_something_on_cuts_it_short() {
    let rig = Rig::new(vec![head("DP-1"), head("DP-2")], Vec::new());
    rig.trials.try_change(&[OutputConfig { enabled: false, ..head("DP-2").to_config() }], LONG).unwrap();
    let (generation, only) = (rig.generation(), |name: &str| [head(name).identity()].into());
    assert!(!rig.trials.cut_short(generation, &only("DP-1")), "the one switched off isn't missed");
    assert!(rig.trials.cut_short(generation, &only("DP-2")));
    assert!(!rig.trials.cut_short(generation + 1, &only("DP-2")), "another trial's");
}

#[test]
fn chained_tests_restore_the_first_arrangement_and_let_go_of_the_monitors() {
    let rig = Rig::new(vec![head("DP-1")], Vec::new());
    rig.trials.try_change(&[scaled("DP-1", 2.0)], LONG).unwrap();
    let first = rig.generation();
    rig.trials.try_change(&[scaled("DP-1", 1.0)], Duration::from_millis(20)).unwrap();
    assert_eq!(rig.trials.expire(first, 1, true), Next::Done);
    assert!(!next(&rig.ends).unwrap().kept);
    assert_eq!(rig.on(), [("DP-1".to_string(), 1.5)]);
    // The countdown's own watcher ends with it.
    let watching = rig.desk.watching.lock().clone().unwrap();
    assert_eq!(next(&watching), None);
}

#[test]
fn a_test_still_ends_when_the_monitors_cannot_be_followed() {
    let rig = Rig::new(vec![head("DP-1")], Vec::new());
    rig.desk.unwatchable.store(true, Ordering::SeqCst);
    rig.trials.try_change(&[scaled("DP-1", 2.0)], Duration::from_millis(20)).unwrap();
    assert!(!next(&rig.ends).unwrap().kept);
    assert_eq!(rig.on(), [("DP-1".to_string(), 1.5)]);
}

#[test]
fn an_automatic_arrangement_yields_to_a_test_a_newer_change_and_a_stop() {
    let rig = Rig::new(vec![head("DP-1")], Vec::new());
    let (go, stop) = (AtomicBool::new(false), AtomicBool::new(true));
    let auto = |expected, stop: &AtomicBool| rig.trials.apply_if_active(&[scaled("DP-1", 1.0)], expected, stop).unwrap();
    let before = rig.trials.revision();
    assert!(matches!(auto(before, &stop), Automatic::Stopped), "switched off meanwhile");
    rig.trials.try_change(&[scaled("DP-1", 2.0)], LONG).unwrap();
    assert!(matches!(auto(rig.trials.revision(), &go), Automatic::Yielded), "on trial");
    rig.trials.confirm_and_snapshot().unwrap();
    assert!(matches!(auto(before, &go), Automatic::Yielded), "the screens changed meanwhile");
    assert_eq!(rig.on(), [("DP-1".to_string(), 2.0)]);
    assert!(matches!(auto(rig.trials.revision(), &go), Automatic::Applied(_)));
    assert_eq!(rig.on(), [("DP-1".to_string(), 1.0)]);
}

#[test]
fn whatever_an_automatic_arrangement_yielded_to_says_when_it_is_over() {
    let rig = Rig::new(vec![head("DP-1")], Vec::new());
    let made_for = identities(&rig.desk.heads.lock());
    rig.trials.apply_and_snapshot(&[scaled("DP-1", 2.0)]).unwrap();
    assert_eq!(next(&rig.ends), Some(Ended { kept: true, connected: made_for }), "applied without a test");
    // Refused outright, as a change and as a test.
    rig.desk.refuse.store(2, Ordering::SeqCst);
    assert!(rig.trials.apply_and_snapshot(&[scaled("DP-1", 1.0)]).is_err());
    assert!(!next(&rig.ends).unwrap().kept);
    assert!(rig.trials.try_change(&[scaled("DP-1", 1.0)], LONG).is_err());
    assert!(!next(&rig.ends).unwrap().kept);
    // A refused change leaves a running test alone.
    rig.trials.try_change(&[scaled("DP-1", 1.0)], LONG).unwrap();
    rig.desk.refuse.store(1, Ordering::SeqCst);
    assert!(rig.trials.apply_and_snapshot(&[scaled("DP-1", 1.25)]).is_err());
    assert!(rig.trials.remaining().is_some() && rig.ends.is_empty());
    // Keeping or undoing nothing isn't a change: a profile on its way goes on.
    assert!(rig.trials.revert_now().unwrap());
    let revision = rig.trials.revision();
    assert!(!rig.trials.revert_now().unwrap() && rig.trials.confirm_and_snapshot().unwrap().is_none());
    assert_eq!(rig.trials.revision(), revision);
}
