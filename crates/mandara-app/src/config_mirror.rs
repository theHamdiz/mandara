//! Studio forwards preference edits; the shell keeps unrelated live settings.

use std::collections::HashSet;
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::Duration;

use std::sync::{Arc, Mutex};

use anyhow::Result;
use mandara_config::{ShellConfig, patch::ConfigPatch};
use mandara_ui::state::{Delivery, Queued};

/// One coalesced request waits while the previous delivery is in flight.
const PENDING_CONFIGS: usize = 1;

/// A restart the shell hasn't taken is sent again after this, doubling up
/// to [`RESTART_RETRY_MAX`], until the shell takes it or a newer edit
/// carries it.
const RESTART_RETRY_FIRST: Duration = Duration::from_secs(1);
const RESTART_RETRY_MAX: Duration = Duration::from_secs(60);

type Pending = Arc<Mutex<Option<Request>>>;

struct Request {
    before: Arc<ShellConfig>,
    after: Arc<ShellConfig>,
    /// Plugins switched off by an edit merged into this request and back on
    /// by a later one: on at `before` and at `after`, so the patch between
    /// them doesn't show the off. The shell restarts them instead.
    cycled: Vec<String>,
    reply: async_channel::Sender<Delivery>,
}

pub struct Mirror {
    requests: async_channel::Sender<()>,
    pending: Pending,
    alive: Arc<AtomicBool>,
    /// The delivery thread, woken from a retry pause by a new request.
    worker: Option<std::thread::Thread>,
    /// The plugins on unless switched off; any other is on only once
    /// switched on (listed in `enabled`).
    on_by_default: HashSet<String>,
}

impl Mirror {
    pub fn start(socket: PathBuf, alive: Arc<AtomicBool>, on_by_default: HashSet<String>) -> Result<Self> {
        let (requests, receiver) = async_channel::bounded(PENDING_CONFIGS);
        let pending = Pending::default();
        let (worker_alive, worker_pending) = (alive.clone(), pending.clone());
        let worker = std::thread::Builder::new()
            .name("mandara-studio-mirror".into())
            .spawn(move || {
                let deliver = |patch: ConfigPatch| {
                    let Ok(json) = serde_json::to_string(&patch) else {
                        return Answer::Lost;
                    };
                    answer(crate::ipc::send(&socket, &["config".into(), "patch".into(), json]))
                };
                forward(receiver, &worker_pending, &worker_alive, deliver, std::thread::park_timeout);
            })?;
        Ok(Self {
            requests,
            pending,
            alive,
            worker: Some(worker.thread().clone()),
            on_by_default,
        })
    }

    /// Known offline: save locally while still trying to reconnect (the
    /// reply still says what a shell that answers after all left out).
    /// Otherwise wait for the shell's reply before trusting it to save these
    /// edits. `None` once the worker is gone.
    pub fn queue(&self, mut before: Arc<ShellConfig>, after: Arc<ShellConfig>) -> Option<Queued> {
        let wait = self.alive.load(Ordering::Relaxed);
        let (reply, received) = async_channel::bounded(1);
        let mut slot = self.pending.lock().unwrap_or_else(|e| e.into_inner());
        let mut cycled = Vec::new();
        if let Some(old) = slot.take() {
            cycled = merged_cycles(&old, &after, &self.on_by_default);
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
        Some(Queued {
            reply: received,
            offline: !wait,
        })
    }
}

/// What became of one patch sent to the shell.
#[derive(Clone, Debug, PartialEq, Eq)]
enum Answer {
    /// Applied. `restarts`: the reply lists what the shell restarted, so it
    /// reads restarts; an older shell applies the edits and leaves it out.
    /// `delivered`: whether it applied every setting, or left some out.
    Taken { restarts: bool, delivered: Delivery },
    /// The shell answered no: busy, late, or the edit didn't apply. It
    /// says nothing about what the shell can read.
    Refused,
    /// No answer: the shell isn't running, or the socket broke.
    Lost,
}

/// What the shell's answer to a patch says became of it.
fn answer(reply: Result<crate::ipc::WireResponse>) -> Answer {
    match reply {
        Ok(reply) if reply.ok => Answer::Taken {
            restarts: ConfigPatch::reads_restarts(reply.data.as_ref()),
            delivered: delivery(reply.data.as_ref()),
        },
        Ok(_) => Answer::Refused,
        Err(_) => Answer::Lost,
    }
}
/// What the shell's reply to `config patch` says: applied whole, or all
/// but the settings it lists as rejected (an older shell can't read them).
fn delivery(data: Option<&serde_json::Value>) -> Delivery {
    let rejected: Vec<String> = data
        .and_then(|data| data.get("rejected"))
        .and_then(serde_json::Value::as_array)
        .map(|settings| {
            settings
                .iter()
                .filter_map(|setting| setting.as_str().map(str::to_string))
                .collect()
        })
        .unwrap_or_default();
    if rejected.is_empty() {
        Delivery::Applied(Vec::new())
    } else {
        Delivery::Partial {
            applied: Vec::new(),
            declined: rejected,
        }
    }
}

/// `delivered` naming what the shell applied: every setting of the patch
/// (`settings`) but those it declined.
fn with_applied(delivered: Delivery, mut settings: Vec<String>) -> Delivery {
    match delivered {
        Delivery::Applied(_) => Delivery::Applied(settings),
        Delivery::Partial { declined, .. } => {
            settings.retain(|setting| !declined.contains(setting));
            Delivery::Partial {
                applied: settings,
                declined,
            }
        }
        Delivery::Failed => Delivery::Failed,
    }
}


/// What Studio knows of the running shell's restarts, only ever from a
/// patch it applied ([`Answer::Taken`]).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
enum Restarts {
    /// Nothing taken yet from this shell (or it went away since).
    #[default]
    Unknown,
    Read,
    /// It applied a patch and listed no restarts: an older shell, which
    /// has no plugin of its own to restart.
    Ignored,
}

fn forward(
    receiver: async_channel::Receiver<()>,
    pending: &Pending,
    alive: &AtomicBool,
    mut deliver: impl FnMut(ConfigPatch) -> Answer,
    mut pause: impl FnMut(Duration),
) {
    // Plugins switched off and back on whose restart no shell took yet.
    let mut owed: Vec<String> = Vec::new();
    let mut retry = RESTART_RETRY_FIRST;
    let mut shell = Restarts::Unknown;
    loop {
        let woke = if owed.is_empty() {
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
                    retry = (retry * 2).min(RESTART_RETRY_MAX);
                    receiver.try_recv().is_ok()
                }
            }
        };
        let request = if woke {
            pending.lock().unwrap_or_else(|e| e.into_inner()).take()
        } else {
            None
        };
        if let Some(request) = &request {
            for id in &request.cycled {
                if !owed.contains(id) {
                    owed.push(id.clone());
                }
            }
        }
        if request.is_none() && owed.is_empty() {
            continue;
        }
        // The request's edits, or on a retry the restarts alone: the edits
        // of a failed request were saved by Studio itself.
        let planned = match &request {
            Some(request) => patch(request),
            None => Some(ConfigPatch::default()),
        };
        // The settings the request's edits change, which its reply names.
        let mut settings = Vec::new();
        let outcome = planned.map(|mut patch| {
            if request.is_some() {
                settings = patch.settings().collect();
            }
            if shell != Restarts::Ignored {
                for id in &owed {
                    patch.restart(id);
                }
            }
            deliver(patch)
        });
        let ok = matches!(outcome, Some(Answer::Taken { .. }));
        // Not taken: Studio saves the edits itself.
        let reply = match &outcome {
            Some(Answer::Taken { delivered, .. }) => with_applied(delivered.clone(), settings),
            _ => Delivery::Failed,
        };
        match outcome {
            Some(Answer::Taken { restarts, .. }) => {
                shell = if restarts { Restarts::Read } else { Restarts::Ignored };
                owed.clear();
                retry = RESTART_RETRY_FIRST;
            }
            // Perhaps another shell answers next time.
            Some(Answer::Lost) => shell = Restarts::Unknown,
            Some(Answer::Refused) | None => {}
        }
        if shell == Restarts::Ignored {
            // An older shell restarts nothing: nothing is owed or retried.
            owed.clear();
        }
        alive.store(ok, Ordering::Relaxed);
        if let Some(request) = request {
            let _ = request.reply.try_send(reply);
        }
    }
}

/// The patch a request goes out as. A plugin switched off and back on
/// moves in neither plugin list (it is restarted instead), so the shell's
/// own switches stay as they are. `None`: it can't be put as a patch.
fn patch(request: &Request) -> Option<ConfigPatch> {
    if request.cycled.is_empty() {
        return ConfigPatch::between(&request.before, &request.after).ok();
    }
    ConfigPatch::between(&request.before, &steady(&request.before, &request.after, &request.cycled)).ok()
}

/// `after`, keeping `before`'s plugin lists where they differ only in the
/// `moving` plugins: the patch to it leaves those lists alone (a list edit
/// replaces the whole list).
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

/// Whether the config marks plugin `id` switched off. Switching any plugin
/// off (or removing it) lists it in `disabled`; switching it on takes it
/// out again (`mandara_plugins::lifecycle`).
fn off(config: &ShellConfig, id: &str) -> bool {
    config.plugins.disabled.iter().any(|d| d == id)
}

/// Whether plugin `id` is on under `config`, by the shell's rule
/// (`PluginRegistry::is_enabled`): not switched off, and either on by
/// default or switched on.
fn on(config: &ShellConfig, id: &str, on_by_default: &HashSet<String>) -> bool {
    !off(config, id) && (on_by_default.contains(id) || config.plugins.enabled.iter().any(|e| e == id))
}

/// The plugins a merge of pending request `old` with a newer edit ending at
/// `after` would carry as switched off and back on: those of `old`, and
/// those `old` itself switched off. Only ones on at both ends count: one
/// off at `old.before` (an opt-in plugin switched on, off and on again) is
/// switched on by the patch itself, and one still off at `after` is
/// switched off by it.
fn merged_cycles(old: &Request, after: &ShellConfig, on_by_default: &HashSet<String>) -> Vec<String> {
    let newly = old.after.plugins.disabled.iter().filter(|id| on(&old.before, id, on_by_default));
    let mut cycled: Vec<String> = Vec::new();
    for id in old.cycled.iter().chain(newly) {
        if on(after, id, on_by_default) && !cycled.contains(id) {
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
    ) -> Option<async_channel::Receiver<Delivery>> {
        mirror
            .queue(Arc::new(before.clone()), Arc::new(after.clone()))
            .map(|queued| queued.reply)
    }

    /// Whether the shell took the edits whole (Studio leaves saving them to
    /// it) or not at all; a partial apply fails the test, since none of
    /// these expect one.
    fn applied(delivered: Delivery) -> bool {
        match delivered {
            Delivery::Applied(_) => true,
            Delivery::Failed => false,
            partial @ Delivery::Partial { .. } => panic!("unexpected partial apply: {partial:?}"),
        }
    }

    /// The answer of a shell that took a patch whole; `restarts`: one that
    /// reads restarts.
    fn taken(restarts: bool) -> Answer {
        Answer::Taken { restarts, delivered: Delivery::Applied(Vec::new()) }
    }

    /// Runs the delivery loop without pausing between retries.
    fn fwd(requests: async_channel::Receiver<()>, mirror: &Mirror, mut deliver: impl FnMut(ConfigPatch) -> bool) {
        forward(requests, &mirror.pending, &mirror.alive, |patch| if deliver(patch) { taken(true) } else { Answer::Lost }, |_| {});
    }

    /// [`forward`] for a test that leaves the queue open: closed if the
    /// worker still runs after `BOUND`, so one that stops retrying (or
    /// waits for an edit that never comes) fails the test instead of
    /// hanging it.
    fn forward_bounded(requests: async_channel::Receiver<()>, mirror: &Mirror, deliver: impl FnMut(ConfigPatch) -> Answer + Send) {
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
                on_by_default: ["window-switcher"].map(String::from).into(),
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
            reply.recv_blocking().map(applied),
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
        assert_eq!(latest.recv_blocking().map(applied), Ok(true));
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
        assert_eq!(reply.recv_blocking().map(applied), Ok(true));
    }

    /// The shell end of a patch: it applies the edits, then, if it reads
    /// restarts, restarts each listed plugin that is on (counting them).
    struct Shell {
        config: ShellConfig,
        reads_restarts: bool,
        restarted: Vec<String>,
    }

    impl Shell {
        fn new(config: &ShellConfig) -> Self {
            Self { config: config.clone(), reads_restarts: true, restarted: Vec::new() }
        }

        fn take(&mut self, patch: &ConfigPatch) -> Answer {
            self.config = patch.apply(&self.config).unwrap();
            if self.reads_restarts {
                self.restarted.extend(patch.restarts().iter().filter(|id| !off(&self.config, id)).cloned());
            }
            taken(self.reads_restarts)
        }
    }

    /// Switching a plugin off and back on before the first edit went out
    /// reaches the shell as one patch that restarts it: its overlay,
    /// previews and history are let go once, and no switch is written.
    #[test]
    fn a_plugin_switched_off_and_on_while_pending_is_restarted_once() {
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
        let mut taller = back.clone();
        taller.bar_mut().height = 41.0;
        let mut shell = Shell::new(&on);
        let mut patches = Vec::new();
        forward(requests, &mirror.pending, &mirror.alive, |patch| {
            patches.push(patch.clone());
            if patches.len() == 1 {
                // A plain edit next: the taken restart doesn't go again.
                queue(&mirror, &back, &taller);
                mirror.requests.close();
            }
            shell.take(&patch)
        }, |_| {});
        assert_eq!(patches.len(), 2);
        assert!(patches[1].restarts().is_empty());
        assert_eq!(shell.restarted, [id], "restarted exactly once");
        assert!(!super::off(&shell.config, id), "still on, its switch never written");
        assert_eq!(shell.config.plugins, on.plugins);
        assert_eq!(shell.config.bar().height, 41.0, "with the other edits");
        assert_eq!(reply.recv_blocking().map(applied), Ok(true));
    }

    /// An opt-in plugin switched on, off and on again while the first edit
    /// waits was never on to restart: the patch switches it on.
    #[test]
    fn an_opt_in_plugin_switched_on_off_and_on_while_pending_ends_up_on() {
        let (mirror, requests) = fixture(true);
        let (id, name) = ("backups", "Backups");
        let before = ShellConfig::default();
        let mut on = before.clone();
        mandara_plugins::lifecycle::set_enabled(&mut on, id, name, true, None).unwrap();
        let mut off = on.clone();
        mandara_plugins::lifecycle::set_enabled(&mut off, id, name, false, None).unwrap();
        let mut back = off.clone();
        mandara_plugins::lifecycle::set_enabled(&mut back, id, name, true, None).unwrap();
        queue(&mirror, &before, &on);
        queue(&mirror, &on, &off);
        let reply = queue(&mirror, &off, &back).unwrap();
        mirror.requests.close();
        let mut shell = Shell::new(&before);
        forward(requests, &mirror.pending, &mirror.alive, |patch| shell.take(&patch), |_| {});
        assert_eq!(state(&shell.config, id), (true, false), "switched on");
        assert!(shell.restarted.is_empty(), "nothing was running to restart");
        assert_eq!(reply.recv_blocking().map(applied), Ok(true));
    }

    /// An opt-in plugin switched off and back on, then dropped from the
    /// plugin lists by a later edit (a profile), is off by then: nothing
    /// to restart, and the patch switches it off.
    #[test]
    fn a_cycled_opt_in_plugin_dropped_from_the_lists_stays_off() {
        let (mirror, requests) = fixture(true);
        let (id, name) = ("backups", "Backups");
        let mut before = ShellConfig::default();
        before.plugins.enabled.push(id.into());
        let mut off = before.clone();
        mandara_plugins::lifecycle::set_enabled(&mut off, id, name, false, None).unwrap();
        let mut back = off.clone();
        mandara_plugins::lifecycle::set_enabled(&mut back, id, name, true, None).unwrap();
        let mut dropped = back.clone();
        dropped.plugins.enabled.clear();
        queue(&mirror, &before, &off);
        queue(&mirror, &off, &back);
        queue(&mirror, &back, &dropped);
        mirror.requests.close();
        let mut shell = Shell::new(&before);
        forward(requests, &mirror.pending, &mirror.alive, |patch| shell.take(&patch), |_| {});
        assert_eq!(state(&shell.config, id), (false, false), "out of `enabled`: off");
        assert!(shell.restarted.is_empty());
    }

    /// Only a hidden off asks for a restart: an on that is switched off
    /// again (never started), an off that stays off, and unrelated edits
    /// go as plain patches.
    #[test]
    fn other_merges_restart_nothing() {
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
            let mut restarts = Vec::new();
            fwd(requests, &mirror, |patch| {
                restarts.extend(patch.restarts().to_vec());
                true
            });
            assert!(restarts.is_empty());
        }
    }

    /// Studio switches Screen time (explicitly on) off and back on while
    /// the shell, on its own, switches Window switcher (default-on) and
    /// Calendar off.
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

    /// A restart writes no switch, so the shell's own switch-offs stay.
    #[test]
    fn a_cycle_leaves_the_shells_own_switch_offs_alone() {
        let (before, off, back, shell) = cycle_with_independent_offs();
        let (mirror, requests) = fixture(true);
        queue(&mirror, &before, &off);
        let reply = queue(&mirror, &off, &back).unwrap();
        mirror.requests.close();
        let mut shell = Shell::new(&shell);
        forward(requests, &mirror.pending, &mirror.alive, |patch| shell.take(&patch), |_| {});
        assert_eq!(shell.restarted, ["screen-time"]);
        assert_eq!(state(&shell.config, "screen-time"), (true, false));
        for other in ["window-switcher", "calendar"] {
            assert_eq!(state(&shell.config, other), (false, true), "{other} stays off");
        }
        assert_eq!(reply.recv_blocking().map(applied), Ok(true));
    }

    /// The shell switches the plugin off itself before Studio's restart
    /// lands (here, while it is retried): the restart leaves it off.
    #[test]
    fn a_restart_after_a_shell_side_disable_leaves_the_plugin_off() {
        let (before, off, back, shell) = cycle_with_independent_offs();
        let (mirror, requests) = fixture(true);
        queue(&mirror, &before, &off);
        queue(&mirror, &off, &back);
        let mut shell = Shell::new(&shell);
        let mut calls = 0;
        forward_bounded(requests, &mirror, |patch| {
            calls += 1;
            if calls == 1 {
                // Lost on the way; meanwhile the user switches it off in
                // the shell.
                mandara_plugins::lifecycle::set_enabled(&mut shell.config, "screen-time", "Screen time", false, None).unwrap();
                return Answer::Lost;
            }
            assert!(patch.restarts().contains(&"screen-time".to_string()));
            mirror.requests.close();
            shell.take(&patch)
        });
        assert_eq!(calls, 2, "the restart alone is retried");
        assert_eq!(state(&shell.config, "screen-time"), (false, true), "still off");
        assert!(shell.restarted.is_empty());
    }

    /// A busy or late shell refuses: the restart is retried alone, with
    /// no plugin list in it, and later cycles still go as restarts.
    #[test]
    fn a_busy_refusal_retries_the_restart_alone() {
        let (before, off, back, shell) = cycle_with_independent_offs();
        let (mirror, requests) = fixture(true);
        queue(&mirror, &before, &off);
        let first = queue(&mirror, &off, &back).unwrap();
        let mut shell = Shell::new(&shell);
        let (mut calls, mut retried) = (0, None);
        forward_bounded(requests, &mirror, |patch| {
            calls += 1;
            match calls {
                1 => Answer::Refused,
                2 => {
                    // The retry: the restart, and nothing that could move
                    // a switch the shell holds.
                    retried = Some(patch.clone());
                    let mut moved = shell.config.clone();
                    mandara_plugins::lifecycle::set_enabled(&mut moved, "calendar", "Calendar", true, None).unwrap();
                    assert_eq!(patch.apply(&moved).unwrap(), moved);
                    let taken = shell.take(&patch);
                    // Another cycle afterwards.
                    queue(&mirror, &back, &off);
                    queue(&mirror, &off, &back);
                    taken
                }
                _ => {
                    mirror.requests.close();
                    shell.take(&patch)
                }
            }
        });
        assert_eq!(calls, 3);
        assert_eq!(retried.unwrap().restarts(), ["screen-time"]);
        assert_eq!(shell.restarted, ["screen-time", "screen-time"], "one restart per cycle, still restarts");
        assert_eq!(first.recv_blocking().map(applied), Ok(false), "Studio saves the refused edit itself");
        assert!(mirror.alive.load(Ordering::Relaxed));
    }

    /// A shell that applies a patch without listing restarts is older: it
    /// gets the edits as before (whole lists for a real change, nothing
    /// for a cycle), with no restart to retry, and mirroring carries on.
    /// One that goes away may come back newer: it is asked again.
    #[test]
    fn an_older_shell_detected_from_a_taken_patch_gets_whole_lists() {
        let (before, off, back, shell) = cycle_with_independent_offs();
        let (mirror, requests) = fixture(true);
        queue(&mirror, &before, &off);
        let first = queue(&mirror, &off, &back).unwrap();
        let mut shell = Shell { reads_restarts: false, ..Shell::new(&shell) };
        let mut patches: Vec<ConfigPatch> = Vec::new();
        let mut later = Vec::new();
        forward_bounded(requests, &mirror, |patch| {
            patches.push(patch.clone());
            match patches.len() {
                // The cycle: the shell turns out older.
                1 => {
                    let taken = shell.take(&patch);
                    later.extend(queue(&mirror, &back, &off));
                    taken
                }
                // A real switch-off, then a real switch-on.
                2 => {
                    let taken = shell.take(&patch);
                    later.extend(queue(&mirror, &off, &back));
                    taken
                }
                3 => {
                    let taken = shell.take(&patch);
                    queue(&mirror, &back, &off);
                    later.extend(queue(&mirror, &off, &back));
                    taken
                }
                // A cycle: nothing beyond the final lists. Then the shell
                // goes away…
                4 => Answer::Lost,
                // …and its successor is asked for the restart.
                _ => {
                    mirror.requests.close();
                    shell.reads_restarts = true;
                    shell.take(&patch)
                }
            }
        });
        assert_eq!(patches.len(), 5);
        assert!(patches[..4].iter().all(|p| p.restarts().is_empty() || std::ptr::eq(p, &patches[0])), "after the first, an older shell gets no restarts");
        assert_eq!(patches[4].restarts(), ["screen-time"]);
        assert_eq!(patches[4].apply(&back).unwrap(), back, "the restart alone");
        assert_eq!(first.recv_blocking().map(applied), Ok(true));
        assert_eq!(later[0].recv_blocking().map(applied), Ok(true));
        assert_eq!(later[1].recv_blocking().map(applied), Ok(true));
        assert_eq!(later[2].recv_blocking().map(applied), Ok(false));
        // The real switch-off went as whole lists, as an older shell reads.
        let whole = ConfigPatch::between(&back, &off).unwrap().apply(&before).unwrap();
        assert_eq!(patches[1].apply(&before).unwrap().plugins, whole.plugins);
        // The cycle sent nothing about the lists.
        assert_eq!(patches[3].apply(&before).unwrap().plugins, before.plugins);
        assert_eq!(state(&shell.config, "screen-time"), (true, false));
        assert_eq!(shell.restarted, ["screen-time"]);
    }

    /// Only an applied patch's answer tells what the shell reads; a
    /// refusal (busy, late, full) or no answer says nothing.
    #[test]
    fn only_an_applied_answer_classifies_the_shell() {
        let reply = |ok: bool, data: Option<serde_json::Value>| Ok(crate::ipc::WireResponse { ok, data, error: None });
        assert_eq!(answer(reply(true, Some(ConfigPatch::applied(&[], &[])))), taken(true));
        assert_eq!(answer(reply(true, Some(serde_json::json!({ "applied": true })))), taken(false), "an older shell");
        assert_eq!(answer(reply(false, None)), Answer::Refused);
        assert_eq!(answer(Err(anyhow::anyhow!("connection refused"))), Answer::Lost);
    }

    /// A wake-up whose request an earlier one already took (an edit
    /// queued between the two) sends nothing.
    #[test]
    fn a_wake_up_with_nothing_pending_sends_nothing() {
        let (mirror, requests) = fixture(true);
        mirror.requests.try_send(()).unwrap();
        mirror.requests.close();
        let mut calls = 0;
        forward(requests, &mirror.pending, &mirror.alive, |_| {
            calls += 1;
            taken(true)
        }, |_| {});
        assert_eq!(calls, 0);
    }

    /// An older shell that refuses a cycle gets no retry: it has nothing
    /// to restart.
    #[test]
    fn an_older_shell_gets_no_restart_retries() {
        let (before, off, back, shell) = cycle_with_independent_offs();
        let (mirror, requests) = fixture(true);
        let mut shell = Shell { reads_restarts: false, ..Shell::new(&shell) };
        let mut taller = before.clone();
        taller.bar_mut().height = 41.0;
        queue(&mirror, &before, &taller);
        let (mut calls, mut pauses) = (0, 0);
        std::thread::scope(|s| {
            // The queue stays open a while: a worker that still owed the
            // restart would wait and retry meanwhile.
            s.spawn(|| {
                std::thread::sleep(Duration::from_millis(300));
                mirror.requests.close();
            });
            forward(requests, &mirror.pending, &mirror.alive, |patch| {
                calls += 1;
                if calls == 1 {
                    // Older, as its answer shows; then a cycle it refuses.
                    queue(&mirror, &taller, &off);
                    queue(&mirror, &off, &back);
                    return shell.take(&patch);
                }
                Answer::Refused
            }, |_| {
                pauses += 1;
                mirror.requests.close();
            });
        });
        assert_eq!((calls, pauses), (2, 0), "nothing is waited for or retried");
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
        assert_eq!(first.recv_blocking().map(applied), Ok(true));
        assert_eq!(latest.unwrap().recv_blocking().map(applied), Ok(true));
    }

    /// An older shell applies what it can read and names the rest; Studio
    /// hears which settings, so it saves them itself and says so.
    #[test]
    fn a_partial_apply_names_the_settings_the_shell_left_out() {
        let applied = serde_json::json!({"applied": true});
        assert_eq!(delivery(Some(&applied)), Delivery::Applied(Vec::new()));
        assert_eq!(delivery(None), Delivery::Applied(Vec::new()));
        let partial = serde_json::json!({"applied": "partial", "rejected": ["bars.main.layout"]});
        assert_eq!(
            delivery(Some(&partial)),
            Delivery::Partial {
                applied: Vec::new(),
                declined: vec!["bars.main.layout".into()]
            }
        );
        let (mirror, requests) = fixture(true);
        let a = ShellConfig::default();
        let mut b = a.clone();
        b.bar_mut().height = 37.0;
        b.theme.mode = mandara_config::ThemeMode::Light;
        let settings: Vec<String> = ConfigPatch::between(&a, &b).unwrap().settings().collect();
        assert_eq!(settings.len(), 2, "{settings:?}");
        let reply = queue(&mirror, &a, &b).unwrap();
        mirror.requests.close();
        let declined = serde_json::json!({"applied": "partial", "rejected": [settings[0]]});
        forward(requests, &mirror.pending, &mirror.alive, |_| Answer::Taken { restarts: true, delivered: delivery(Some(&declined)) }, |_| {});
        // Studio also hears what the shell did apply, so a setting it
        // declined before and applies now leaves the notice.
        assert_eq!(
            reply.recv_blocking(),
            Ok(Delivery::Partial {
                applied: vec![settings[1].clone()],
                declined: vec![settings[0].clone()]
            })
        );
        assert!(mirror.alive.load(Ordering::Relaxed), "the shell is still there");
        let (mirror, requests) = fixture(true);
        let reply = queue(&mirror, &a, &b).unwrap();
        mirror.requests.close();
        forward(requests, &mirror.pending, &mirror.alive, |_| Answer::Taken { restarts: true, delivered: delivery(Some(&applied)) }, |_| {});
        assert_eq!(reply.recv_blocking(), Ok(Delivery::Applied(settings)));
    }

    /// Queued while the shell seemed gone, an edit a returning shell takes
    /// only in part still names what it left out.
    #[test]
    fn a_shell_back_from_offline_still_names_what_it_left_out() {
        let (mirror, requests) = fixture(false);
        let a = ShellConfig::default();
        let mut b = a.clone();
        b.bar_mut().height = 37.0;
        let queued = mirror.queue(Arc::new(a), Arc::new(b)).unwrap();
        assert!(queued.offline);
        mirror.requests.close();
        let declined = serde_json::json!({"applied": "partial", "rejected": ["bars.main.height"]});
        forward(requests, &mirror.pending, &mirror.alive, |_| Answer::Taken { restarts: true, delivered: delivery(Some(&declined)) }, |_| {});
        assert_eq!(
            queued.reply.recv_blocking(),
            Ok(Delivery::Partial {
                applied: Vec::new(),
                declined: vec!["bars.main.height".into()]
            })
        );
    }

    #[test]
    fn offline_studio_saves_immediately_and_can_reconnect() {
        let (mirror, requests) = fixture(false);
        let queued = mirror.queue(Arc::default(), Arc::default()).unwrap();
        assert!(queued.offline, "Studio saves this edit itself at once");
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
