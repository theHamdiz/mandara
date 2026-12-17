//! Studio forwards preference edits; the shell keeps unrelated live settings.

use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::Duration;

use std::sync::{Arc, Mutex};

use anyhow::Result;
use mandara_config::{ShellConfig, patch::ConfigPatch};

/// One coalesced request waits while the previous delivery is in flight.
const PENDING_CONFIGS: usize = 1;

/// After a failed delivery left a switched-off-and-on plugin unsettled, the
/// first retry waits this long, doubling up to [`SETTLE_RETRY_MAX`], until
/// the shell takes it or a newer edit carries it.
const SETTLE_RETRY_FIRST: Duration = Duration::from_secs(1);
const SETTLE_RETRY_MAX: Duration = Duration::from_secs(60);

type Pending = Arc<Mutex<Option<Request>>>;

struct Request {
    before: Arc<ShellConfig>,
    after: Arc<ShellConfig>,
    /// Plugins switched off by an edit merged into this request and back on
    /// by a later one: on at `before` and at `after`, so one patch between
    /// them would hide the off the shell must act on (see [`cycled`]).
    cycled: Vec<String>,
    reply: async_channel::Sender<bool>,
}

pub struct Mirror {
    requests: async_channel::Sender<()>,
    pending: Pending,
    alive: Arc<AtomicBool>,
    /// The delivery thread, woken from a retry pause by a new request.
    worker: Option<std::thread::Thread>,
}

impl Mirror {
    pub fn start(socket: PathBuf, alive: Arc<AtomicBool>) -> Result<Self> {
        let (requests, receiver) = async_channel::bounded(PENDING_CONFIGS);
        let pending = Pending::default();
        let (worker_alive, worker_pending) = (alive.clone(), pending.clone());
        let worker = std::thread::Builder::new()
            .name("mandara-studio-mirror".into())
            .spawn(move || {
                let deliver = |patch: ConfigPatch| {
                    let Ok(json) = serde_json::to_string(&patch) else {
                        return Delivery::Lost;
                    };
                    match crate::ipc::send(&socket, &["config".into(), "patch".into(), json]) {
                        Ok(reply) if reply.ok => Delivery::Taken,
                        Ok(_) => Delivery::Refused,
                        Err(_) => Delivery::Lost,
                    }
                };
                forward(receiver, &worker_pending, &worker_alive, deliver, std::thread::park_timeout);
            })?;
        Ok(Self {
            requests,
            pending,
            alive,
            worker: Some(worker.thread().clone()),
        })
    }

    /// Known offline: save locally while still trying to reconnect. Otherwise
    /// wait for the shell's reply before trusting it to save these edits.
    pub fn queue(
        &self,
        mut before: Arc<ShellConfig>,
        after: Arc<ShellConfig>,
    ) -> Option<async_channel::Receiver<bool>> {
        let wait = self.alive.load(Ordering::Relaxed);
        let (reply, received) = async_channel::bounded(1);
        let mut slot = self.pending.lock().unwrap_or_else(|e| e.into_inner());
        let mut cycled = Vec::new();
        if let Some(old) = slot.take() {
            cycled = merged_cycles(&old, &after);
            before = old.before;
        }
        *slot = Some(Request {
            before,
            after,
            cycled,
            reply,
        });
        if self.requests.is_closed() {
            slot.take();
            return None;
        }
        // A full wake-up channel already points at this pending request.
        let _ = self.requests.try_send(());
        if let Some(worker) = &self.worker {
            worker.unpark();
        }
        wait.then_some(received)
    }
}

/// What became of one patch sent to the shell.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Delivery {
    Taken,
    /// The shell answered no: an older one refuses edits it can't read.
    Refused,
    /// No answer: the shell isn't running, or the socket broke.
    Lost,
}

/// Whether the shell reads [`ConfigPatch::member`] edits. One older than
/// them refuses every patch holding one, so once a member patch is refused
/// by a shell never seen taking one, the rest of the session goes in whole
/// values, as before them.
#[derive(Default)]
struct Members {
    taken: bool,
    refused: bool,
}

impl Members {
    /// Sends `patches` in order, each only once the one before was taken:
    /// whether all were, and whether this shell just turned out to refuse
    /// member edits.
    fn send(&mut self, patches: Vec<ConfigPatch>, deliver: &mut impl FnMut(ConfigPatch) -> Delivery) -> (bool, bool) {
        for patch in patches {
            let members = patch.has_members();
            match deliver(patch) {
                Delivery::Taken => self.taken |= members,
                Delivery::Refused if members && !self.taken => {
                    self.refused = true;
                    return (false, true);
                }
                Delivery::Refused | Delivery::Lost => return (false, false),
            }
        }
        (true, false)
    }
}

fn forward(
    receiver: async_channel::Receiver<()>,
    pending: &Pending,
    alive: &AtomicBool,
    mut deliver: impl FnMut(ConfigPatch) -> Delivery,
    mut pause: impl FnMut(Duration),
) {
    // Plugins a failed delivery may have left between their off and on,
    // with the edit they must end as.
    let mut unsettled: Vec<String> = Vec::new();
    let mut target: Option<Arc<ShellConfig>> = None;
    let mut retry = SETTLE_RETRY_FIRST;
    let mut members = Members::default();
    loop {
        let woke = if unsettled.is_empty() {
            if receiver.recv_blocking().is_err() {
                break;
            }
            true
        } else {
            match receiver.try_recv() {
                Ok(()) => true,
                Err(async_channel::TryRecvError::Closed) => break,
                Err(async_channel::TryRecvError::Empty) => {
                    pause(retry);
                    retry = (retry * 2).min(SETTLE_RETRY_MAX);
                    receiver.try_recv().is_ok()
                }
            }
        };
        let request = if woke {
            pending.lock().unwrap_or_else(|e| e.into_inner()).take()
        } else {
            None
        };
        let Some(request) = request else {
            // Retry: bring each unsettled plugin to the latest edit.
            if let Some(goal) = &target {
                let settling = if members.refused { whole_lists(goal) } else { settle(&unsettled, goal) };
                let (mut ok, old_shell) = members.send(vec![settling], &mut deliver);
                if old_shell {
                    ok = members.send(vec![whole_lists(goal)], &mut deliver).0;
                }
                alive.store(ok, Ordering::Relaxed);
                if ok {
                    unsettled.clear();
                    target = None;
                    retry = SETTLE_RETRY_FIRST;
                }
            }
            continue;
        };
        for id in &request.cycled {
            if !unsettled.contains(id) {
                unsettled.push(id.clone());
            }
        }
        let planned = if members.refused { whole_steps(&request, &unsettled) } else { steps(&request, &unsettled) };
        let (mut ok, old_shell) = planned.map_or((false, false), |steps| members.send(steps, &mut deliver));
        if old_shell {
            // Whole plugin lists, as Studio has them, settle the rest too.
            ok = whole_steps(&request, &unsettled).is_some_and(|steps| members.send(steps, &mut deliver).0);
        }
        if ok {
            unsettled.clear();
            retry = SETTLE_RETRY_FIRST;
        }
        target = (!unsettled.is_empty()).then(|| request.after.clone());
        alive.store(ok, Ordering::Relaxed);
        let _ = request.reply.try_send(ok);
    }
}

/// The patches a request goes out as, each only once the one before was
/// taken. A request that switched plugins off and back on goes in two:
/// with them off, so the shell sees them stop (overlays, caches and history
/// released) before they start again, then back to the latest edit. Those
/// plugins (and any `unsettled` by a failed delivery) move only their own
/// entries of the plugin lists, so a plugin the shell switched off (or on)
/// meanwhile stays as it is.
/// `None`: the request can't be put as a patch.
fn steps(request: &Request, unsettled: &[String]) -> Option<Vec<ConfigPatch>> {
    // Nothing moving (no cycle, nothing unsettled): the plain patch, with
    // no copy of the config to keep the plugin lists out of it.
    if unsettled.is_empty() {
        return Some(vec![ConfigPatch::between(&request.before, &request.after).ok()?]);
    }
    let mut first = ConfigPatch::between(&request.before, &steady(&request.before, &request.after, unsettled)).ok()?;
    if request.cycled.is_empty() {
        first.extend(settle(unsettled, &request.after));
        return Some(vec![first]);
    }
    for id in &request.cycled {
        first.member(&["plugins", "disabled"], id, true);
        first.member(&["plugins", "enabled"], id, false);
    }
    Some(vec![first, settle(unsettled, &request.after)])
}

/// [`steps`] for a shell older than member edits: whole values, the cycle
/// through a copy of `after` with its plugins off. While any plugin is
/// `unsettled`, the last patch carries Studio's whole plugin lists, so an
/// edit that leaves the lists alone still brings it back.
fn whole_steps(request: &Request, unsettled: &[String]) -> Option<Vec<ConfigPatch>> {
    let mut steps = whole_cycle(request)?;
    if let Some(last) = steps.last_mut().filter(|_| !unsettled.is_empty()) {
        last.extend(whole_lists(&request.after));
    }
    Some(steps)
}

/// [`whole_steps`] without what an earlier delivery left unsettled.
fn whole_cycle(request: &Request) -> Option<Vec<ConfigPatch>> {
    if request.cycled.is_empty() {
        return Some(vec![ConfigPatch::between(&request.before, &request.after).ok()?]);
    }
    let mut through = (*request.after).clone();
    for id in &request.cycled {
        through.plugins.enabled.retain(|e| e != id);
        if !off(&through, id) {
            through.plugins.disabled.push(id.clone());
        }
    }
    Some(vec![ConfigPatch::between(&request.before, &through).ok()?, ConfigPatch::between(&through, &request.after).ok()?])
}

/// `target`'s plugin lists as whole values (for a shell older than member
/// edits).
fn whole_lists(target: &ShellConfig) -> ConfigPatch {
    let mut patch = ConfigPatch::default();
    patch.set(&["plugins", "enabled"], serde_json::Value::from(target.plugins.enabled.clone()));
    patch.set(&["plugins", "disabled"], serde_json::Value::from(target.plugins.disabled.clone()));
    patch
}

/// `after`, keeping `before`'s plugin lists where they differ only in the
/// `moving` plugins: the patch to it leaves those lists alone (a list edit
/// replaces the whole list), and [`settle`] moves those plugins.
fn steady(before: &ShellConfig, after: &ShellConfig, moving: &[String]) -> ShellConfig {
    let mut steady = after.clone();
    let others = |list: &[String]| list.iter().filter(|id| !moving.contains(id)).cloned().collect::<Vec<_>>();
    for (list, old) in [
        (&mut steady.plugins.enabled, &before.plugins.enabled),
        (&mut steady.plugins.disabled, &before.plugins.disabled),
    ] {
        if others(list) == others(old) {
            list.clone_from(old);
        }
    }
    steady
}

/// Puts each plugin's own entries of the plugin lists where `target` has
/// them, whatever the shell holds now.
fn settle(ids: &[String], target: &ShellConfig) -> ConfigPatch {
    let mut patch = ConfigPatch::default();
    for id in ids {
        patch.member(&["plugins", "disabled"], id, off(target, id));
        patch.member(&["plugins", "enabled"], id, target.plugins.enabled.contains(id));
    }
    patch
}

/// Whether the config marks plugin `id` switched off. Switching any plugin
/// off (or removing it) lists it in `disabled`; switching it on takes it
/// out again (`mandara_plugins::lifecycle`).
fn off(config: &ShellConfig, id: &str) -> bool {
    config.plugins.disabled.iter().any(|d| d == id)
}

/// The plugins a merge of pending request `old` with a newer edit ending at
/// `after` would carry as switched off and back on: those of `old`, and
/// those `old` itself switched off. Only ones on at both ends count: a
/// plugin still off at `after` is switched off by the patch itself.
fn merged_cycles(old: &Request, after: &ShellConfig) -> Vec<String> {
    let newly = old.after.plugins.disabled.iter().filter(|id| !off(&old.before, id));
    let mut cycled: Vec<String> = Vec::new();
    for id in old.cycled.iter().chain(newly) {
        if !off(after, id) && !cycled.contains(id) {
            cycled.push(id.clone());
        }
    }
    cycled
}

#[cfg(test)]
mod tests {
    use super::*;

    fn queue(
        mirror: &Mirror,
        before: &ShellConfig,
        after: &ShellConfig,
    ) -> Option<async_channel::Receiver<bool>> {
        mirror.queue(Arc::new(before.clone()), Arc::new(after.clone()))
    }

    /// Runs the delivery loop without pausing between retries.
    fn fwd(requests: async_channel::Receiver<()>, mirror: &Mirror, mut deliver: impl FnMut(ConfigPatch) -> bool) {
        forward(requests, &mirror.pending, &mirror.alive, |patch| if deliver(patch) { Delivery::Taken } else { Delivery::Lost }, |_| {});
    }

    /// [`fwd`] for a test that leaves the queue open: closed if the worker
    /// still runs after `BOUND`, so one that stops retrying (or waits for
    /// an edit that never comes) fails the test instead of hanging it.
    fn fwd_bounded(requests: async_channel::Receiver<()>, mirror: &Mirror, mut deliver: impl FnMut(ConfigPatch) -> bool + Send) {
        forward_bounded(requests, mirror, move |patch| if deliver(patch) { Delivery::Taken } else { Delivery::Lost });
    }

    /// [`forward`] closed after a bound, like [`fwd_bounded`].
    fn forward_bounded(requests: async_channel::Receiver<()>, mirror: &Mirror, deliver: impl FnMut(ConfigPatch) -> Delivery + Send) {
        const BOUND: Duration = Duration::from_secs(10);
        let (done, finished) = std::sync::mpsc::channel();
        std::thread::scope(|s| {
            s.spawn(move || {
                forward(requests, &mirror.pending, &mirror.alive, deliver, |_| {});
                let _ = done.send(());
            });
            if finished.recv_timeout(BOUND).is_err() {
                mirror.requests.close();
            }
        });
    }

    fn fixture(alive: bool) -> (Mirror, async_channel::Receiver<()>) {
        let (requests, receiver) = async_channel::bounded(PENDING_CONFIGS);
        (
            Mirror {
                requests,
                pending: Pending::default(),
                alive: Arc::new(AtomicBool::new(alive)),
                worker: None,
            },
            receiver,
        )
    }

    #[test]
    fn failed_delivery_is_reported_even_after_a_successful_ping() {
        let (mirror, requests) = fixture(true);
        let reply = queue(&mirror, &ShellConfig::default(), &ShellConfig::default()).unwrap();
        assert!(
            reply.try_recv().is_err(),
            "queueing is not an acknowledgement"
        );
        mirror.requests.close();
        fwd(requests, &mirror, |_| false);
        assert_eq!(
            reply.recv_blocking(),
            Ok(false),
            "Studio must persist this edit itself"
        );
        assert!(!mirror.alive.load(Ordering::Relaxed));
    }

    #[test]
    fn pending_edits_coalesce_without_losing_a_different_setting() {
        let (mirror, requests) = fixture(true);
        let a = ShellConfig::default();
        let mut b = a.clone();
        b.bar_mut().height = 37.0;
        let old = queue(&mirror, &a, &b).unwrap();
        let mut c = b.clone();
        c.theme.mode = mandara_config::ThemeMode::Light;
        let latest = queue(&mirror, &b, &c).unwrap();
        assert!(
            old.recv_blocking().is_err(),
            "only the latest edit confirms delivery"
        );
        assert_eq!(requests.len(), PENDING_CONFIGS);
        mirror.requests.close();
        let mut sent = Vec::new();
        fwd(requests, &mirror, |patch| {
            sent.push(patch.apply(&a).unwrap());
            true
        });
        assert_eq!(sent, [c]);
        assert_eq!(latest.recv_blocking(), Ok(true));
    }

    #[test]
    fn coalescing_revoke_then_regrant_preserves_the_new_permission_generation() {
        let dir = tempfile::tempdir().unwrap();
        let mut store =
            mandara_config::store::ConfigStore::open(dir.path().join("config.toml")).unwrap();
        store.update(|config| {
            config
                .plugins
                .set_granted("workshop", "wallpaper.live", true);
        });
        let before = store.get().clone();
        let (mirror, requests) = fixture(true);
        store.update(|config| {
            config
                .plugins
                .set_granted("workshop", "wallpaper.live", false);
        });
        let revoked = store.get().clone();
        queue(&mirror, &before, &revoked);
        store.update(|config| {
            config
                .plugins
                .set_granted("workshop", "wallpaper.live", true);
        });
        let restored = store.get().clone();
        let reply = queue(&mirror, &revoked, &restored).unwrap();
        mirror.requests.close();
        fwd(requests, &mirror, |patch| {
            let delivered = patch.apply(&before).unwrap();
            assert_eq!(
                delivered.plugins.granted("workshop"),
                before.plugins.granted("workshop")
            );
            assert_eq!(delivered.plugins.grants["workshop"].generation, 3);
            true
        });
        assert_eq!(reply.recv_blocking(), Ok(true));
    }

    /// Switching a plugin off and back on before the first edit went out
    /// still reaches the shell as an off, then an on: one coalesced patch
    /// would leave its overlay, previews and history running (#328).
    #[test]
    fn a_plugin_switched_off_and_on_while_pending_is_delivered_off_first() {
        let (mirror, requests) = fixture(true);
        let id = "window-switcher";
        let on = ShellConfig::default();
        let mut off = on.clone();
        mandara_plugins::lifecycle::set_enabled(&mut off, id, "Window switcher", false, None).unwrap();
        off.bar_mut().height = 37.0;
        let mut back = off.clone();
        mandara_plugins::lifecycle::set_enabled(&mut back, id, "Window switcher", true, None).unwrap();
        queue(&mirror, &on, &off);
        let reply = queue(&mirror, &off, &back).unwrap();
        mirror.requests.close();
        let mut shell = on.clone();
        let mut seen = Vec::new();
        fwd(requests, &mirror, |patch| {
            shell = patch.apply(&shell).unwrap();
            seen.push(shell.plugins.disabled.iter().any(|d| d == id));
            true
        });
        assert_eq!(seen, [true, false], "the shell sees the plugin go off, then on");
        assert_eq!(shell, back, "and ends at the latest edit");
        assert_eq!(reply.recv_blocking(), Ok(true));
    }

    /// Only a hidden off splits a delivery: an on that is switched off again
    /// (never started), an off that stays off, and unrelated edits each go
    /// in one patch.
    #[test]
    fn other_merges_stay_one_patch() {
        let id = "window-switcher";
        let name = "Window switcher";
        let on = ShellConfig::default();
        let mut off = on.clone();
        mandara_plugins::lifecycle::set_enabled(&mut off, id, name, false, None).unwrap();
        let mut back = off.clone();
        mandara_plugins::lifecycle::set_enabled(&mut back, id, name, true, None).unwrap();
        let mut off_again = back.clone();
        mandara_plugins::lifecycle::set_enabled(&mut off_again, id, name, false, None).unwrap();
        let mut taller = off.clone();
        taller.bar_mut().height = 41.0;
        for chain in [[&off, &back, &off_again], [&on, &off, &taller]] {
            let (mirror, requests) = fixture(true);
            queue(&mirror, chain[0], chain[1]);
            queue(&mirror, chain[1], chain[2]);
            mirror.requests.close();
            let mut patches = 0;
            fwd(requests, &mirror, |_| {
                patches += 1;
                true
            });
            assert_eq!(patches, 1);
        }
        // Three merges that hide the off still split once, and a failed
        // first step reports the whole request failed.
        let (mirror, requests) = fixture(true);
        queue(&mirror, &on, &off);
        queue(&mirror, &off, &back);
        let mut taller_back = back.clone();
        taller_back.bar_mut().height = 41.0;
        let reply = queue(&mirror, &back, &taller_back).unwrap();
        mirror.requests.close();
        let mut patches = 0;
        fwd(requests, &mirror, |_| {
            patches += 1;
            false
        });
        assert_eq!(patches, 1, "nothing more is sent after a failed step");
        assert_eq!(reply.recv_blocking(), Ok(false));
    }

    /// Studio switches Screen time (explicitly on) off and back on while
    /// the shell, on its own, switches Window switcher (default-on) and
    /// Calendar off: every step moves only Screen time's entries.
    fn cycle_with_independent_offs() -> (ShellConfig, ShellConfig, ShellConfig, ShellConfig) {
        let mut before = ShellConfig::default();
        before.plugins.enabled = vec!["screen-time".into(), "calendar".into()];
        let mut off = before.clone();
        off.plugins.enabled.retain(|e| e != "screen-time");
        off.plugins.disabled.push("screen-time".into());
        let mut back = off.clone();
        back.plugins.disabled.retain(|d| d != "screen-time");
        back.plugins.enabled.push("screen-time".into());
        let mut shell = before.clone();
        shell.plugins.disabled.push("window-switcher".into());
        shell.plugins.enabled.retain(|e| e != "calendar");
        shell.plugins.disabled.push("calendar".into());
        (before, off, back, shell)
    }

    fn state(config: &ShellConfig, id: &str) -> (bool, bool) {
        (config.plugins.enabled.iter().any(|e| e == id), off(config, id))
    }

    #[test]
    fn a_cycle_leaves_the_shells_own_switch_offs_alone() {
        let (before, off, back, mut shell) = cycle_with_independent_offs();
        let (mirror, requests) = fixture(true);
        queue(&mirror, &before, &off);
        let reply = queue(&mirror, &off, &back).unwrap();
        mirror.requests.close();
        let mut seen = Vec::new();
        fwd(requests, &mirror, |patch| {
            shell = patch.apply(&shell).unwrap();
            seen.push(state(&shell, "screen-time"));
            for other in ["window-switcher", "calendar"] {
                assert_eq!(state(&shell, other), (false, true), "{other} stays off");
            }
            true
        });
        assert_eq!(seen, [(false, true), (true, false)], "off, then on");
        assert_eq!(reply.recv_blocking(), Ok(true));
    }

    /// The shell took the off but not the on: the plugin is brought back
    /// on once the shell takes a patch again, even with no newer edit.
    #[test]
    fn a_failed_second_step_is_settled_on_recovery() {
        let (before, off, back, mut shell) = cycle_with_independent_offs();
        let (mirror, requests) = fixture(true);
        queue(&mirror, &before, &off);
        let reply = queue(&mirror, &off, &back).unwrap();
        let mut calls = 0;
        fwd_bounded(requests, &mirror, |patch| {
            calls += 1;
            if calls == 2 {
                return false;
            }
            shell = patch.apply(&shell).unwrap();
            if calls == 3 {
                mirror.requests.close();
            }
            true
        });
        assert_eq!(calls, 3, "one retry settles it");
        assert_eq!(reply.recv_blocking(), Ok(false), "Studio saves the edit itself too");
        assert_eq!(state(&shell, "screen-time"), (true, false), "on, as Studio left it");
        assert_eq!(state(&shell, "window-switcher"), (false, true));
        assert!(mirror.alive.load(Ordering::Relaxed));
        // A newer edit carries the settling with it, to that edit's state.
        let (before, off, back, mut shell) = cycle_with_independent_offs();
        let (mirror, requests) = fixture(true);
        queue(&mirror, &before, &off);
        queue(&mirror, &off, &back);
        let mut calls = 0;
        let mut taller = back.clone();
        taller.bar_mut().height = 41.0;
        let mut later = None;
        fwd(requests, &mirror, |patch| {
            calls += 1;
            match calls {
                2 => {
                    later = queue(&mirror, &back, &taller);
                    mirror.requests.close();
                    return false;
                }
                _ => shell = patch.apply(&shell).unwrap(),
            }
            true
        });
        assert_eq!(calls, 3, "the newer edit goes out with it, no separate retry");
        assert_eq!(state(&shell, "screen-time"), (true, false));
        assert_eq!(shell.bar().height, 41.0);
        assert_eq!(later.unwrap().recv_blocking(), Ok(true));
    }

    /// A shell older than member edits refuses the first patch holding
    /// one: that request goes again in whole values, and so does the rest
    /// of the session, so mirroring carries on.
    #[test]
    fn an_older_shell_gets_whole_values_and_keeps_mirroring() {
        let (before, off, back, mut shell) = cycle_with_independent_offs();
        let (mirror, requests) = fixture(true);
        queue(&mirror, &before, &off);
        let first = queue(&mirror, &off, &back).unwrap();
        let (mut refused, mut taken) = (0, 0);
        let mut seen = Vec::new();
        let mut taller = back.clone();
        taller.bar_mut().height = 41.0;
        let mut later = Vec::new();
        forward_bounded(
            requests,
            &mirror,
            |patch| {
                if patch.has_members() {
                    refused += 1;
                    return Delivery::Refused;
                }
                shell = patch.apply(&shell).unwrap();
                seen.push(state(&shell, "screen-time"));
                taken += 1;
                match taken {
                    // The cycle went through: a plain edit, then another cycle.
                    2 => later.extend(queue(&mirror, &back, &taller)),
                    3 => {
                        queue(&mirror, &taller, &off);
                        later.extend(queue(&mirror, &off, &taller));
                        mirror.requests.close();
                    }
                    _ => {}
                }
                Delivery::Taken
            },
        );
        assert_eq!(refused, 1, "member edits are tried once, then whole values");
        assert_eq!(first.recv_blocking(), Ok(true));
        assert!(later.iter().all(|r| r.recv_blocking() == Ok(true)), "later edits still mirror");
        assert_eq!(seen, [(false, true), (true, false), (true, false), (false, true), (true, false)]);
        assert_eq!(shell.bar().height, 41.0);
        assert!(mirror.alive.load(Ordering::Relaxed));
    }

    /// An older shell takes a cycle's first whole patch (the plugin off),
    /// loses the second, and gets a plain edit before the retry: that edit
    /// brings the plugin back, though its own lists don't change.
    #[test]
    fn an_older_shell_settles_a_lost_cycle_with_a_later_plain_edit() {
        let (before, off, back, mut shell) = cycle_with_independent_offs();
        let (mirror, requests) = fixture(true);
        queue(&mirror, &before, &off);
        let first = queue(&mirror, &off, &back).unwrap();
        let mut taller = back.clone();
        taller.bar_mut().height = 41.0;
        let (mut taken, mut lost) = (0, false);
        let mut later = None;
        forward_bounded(requests, &mirror, |patch| {
            if patch.has_members() {
                return Delivery::Refused;
            }
            if taken == 1 && !lost {
                // The second step: lost, and the user edits on meanwhile.
                lost = true;
                later = queue(&mirror, &back, &taller);
                mirror.requests.close();
                return Delivery::Lost;
            }
            shell = patch.apply(&shell).unwrap();
            taken += 1;
            Delivery::Taken
        });
        assert!(lost);
        assert_eq!(first.recv_blocking(), Ok(false));
        assert_eq!(later.unwrap().recv_blocking(), Ok(true));
        assert_eq!(state(&shell, "screen-time"), (true, false), "the plain edit brought the plugin back");
        assert_eq!(shell.bar().height, 41.0);
    }

    #[test]
    fn an_edit_queued_during_delivery_is_not_lost_or_reordered() {
        let (mirror, requests) = fixture(true);
        let a = ShellConfig::default();
        let mut b = a.clone();
        b.bar_mut().height = 37.0;
        let first = queue(&mirror, &a, &b).unwrap();
        let mut c = b.clone();
        c.bar_mut().height = 43.0;
        let mut delivered = a.clone();
        let mut latest = None;
        fwd(requests, &mirror, |patch| {
            delivered = patch.apply(&delivered).unwrap();
            if latest.is_none() {
                latest = queue(&mirror, &b, &c);
                mirror.requests.close();
            }
            true
        });
        assert_eq!(delivered, c);
        assert_eq!(first.recv_blocking(), Ok(true));
        assert_eq!(latest.unwrap().recv_blocking(), Ok(true));
    }

    #[test]
    fn offline_studio_saves_immediately_and_can_reconnect() {
        let (mirror, requests) = fixture(false);
        assert!(queue(&mirror, &ShellConfig::default(), &ShellConfig::default()).is_none());
        mirror.requests.close();
        fwd(requests, &mirror, |_| true);
        assert!(mirror.alive.load(Ordering::Relaxed));
    }

    #[test]
    fn stopped_worker_falls_back_to_local_persistence() {
        let (mirror, requests) = fixture(true);
        drop(requests);
        assert!(queue(&mirror, &ShellConfig::default(), &ShellConfig::default()).is_none());
        assert!(mirror.pending.lock().unwrap().is_none());
    }
}
