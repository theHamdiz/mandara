//! Studio forwards preference edits; the shell keeps unrelated live settings.

use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, Ordering};

use std::sync::{Arc, Mutex};

use anyhow::Result;
use mandara_config::{ShellConfig, patch::ConfigPatch};
use mandara_ui::state::{Delivery, Queued};

/// One coalesced request waits while the previous delivery is in flight.
const PENDING_CONFIGS: usize = 1;

type Pending = Arc<Mutex<Option<Request>>>;

struct Request {
    before: Arc<ShellConfig>,
    after: Arc<ShellConfig>,
    reply: async_channel::Sender<Delivery>,
}

pub struct Mirror {
    requests: async_channel::Sender<()>,
    pending: Pending,
    alive: Arc<AtomicBool>,
}

impl Mirror {
    pub fn start(socket: PathBuf, alive: Arc<AtomicBool>) -> Result<Self> {
        let (requests, receiver) = async_channel::bounded(PENDING_CONFIGS);
        let pending = Pending::default();
        let (worker_alive, worker_pending) = (alive.clone(), pending.clone());
        std::thread::Builder::new()
            .name("mandara-studio-mirror".into())
            .spawn(move || {
                forward(receiver, &worker_pending, &worker_alive, |patch| {
                    let Ok(json) = serde_json::to_string(&patch) else {
                        return Delivery::Failed;
                    };
                    match crate::ipc::send(&socket, &["config".into(), "patch".into(), json]) {
                        Ok(reply) if reply.ok => delivery(reply.data.as_ref()),
                        _ => Delivery::Failed,
                    }
                });
            })?;
        Ok(Self {
            requests,
            pending,
            alive,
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
        if let Some(old) = slot.take() {
            before = old.before;
        }
        *slot = Some(Request {
            before,
            after,
            reply,
        });
        if self.requests.is_closed() {
            slot.take();
            return None;
        }
        // A full wake-up channel already points at this pending request.
        let _ = self.requests.try_send(());
        Some(Queued {
            reply: received,
            offline: !wait,
        })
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

fn forward(
    receiver: async_channel::Receiver<()>,
    pending: &Pending,
    alive: &AtomicBool,
    mut deliver: impl FnMut(ConfigPatch) -> Delivery,
) {
    while receiver.recv_blocking().is_ok() {
        let Some(request) = pending.lock().unwrap_or_else(|e| e.into_inner()).take() else {
            continue;
        };
        let delivered =
            ConfigPatch::between(&request.before, &request.after).map_or(Delivery::Failed, |patch| {
                let settings = patch.settings().collect();
                with_applied(deliver(patch), settings)
            });
        alive.store(delivered != Delivery::Failed, Ordering::Relaxed);
        let _ = request.reply.try_send(delivered);
    }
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

    fn fixture(alive: bool) -> (Mirror, async_channel::Receiver<()>) {
        let (requests, receiver) = async_channel::bounded(PENDING_CONFIGS);
        (
            Mirror {
                requests,
                pending: Pending::default(),
                alive: Arc::new(AtomicBool::new(alive)),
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
        forward(requests, &mirror.pending, &mirror.alive, |_| Delivery::Failed);
        assert_eq!(
            reply.recv_blocking(),
            Ok(Delivery::Failed),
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
        forward(requests, &mirror.pending, &mirror.alive, |patch| {
            sent.push(patch.apply(&a).unwrap());
            Delivery::Applied(Vec::new())
        });
        assert_eq!(sent, [c]);
        assert!(matches!(latest.recv_blocking(), Ok(Delivery::Applied(_))));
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
        forward(requests, &mirror.pending, &mirror.alive, |patch| {
            let delivered = patch.apply(&before).unwrap();
            assert_eq!(
                delivered.plugins.granted("workshop"),
                before.plugins.granted("workshop")
            );
            assert_eq!(delivered.plugins.grants["workshop"].generation, 3);
            Delivery::Applied(Vec::new())
        });
        assert!(matches!(reply.recv_blocking(), Ok(Delivery::Applied(_))));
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
        forward(requests, &mirror.pending, &mirror.alive, |patch| {
            delivered = patch.apply(&delivered).unwrap();
            if latest.is_none() {
                latest = queue(&mirror, &b, &c);
                mirror.requests.close();
            }
            Delivery::Applied(Vec::new())
        });
        assert_eq!(delivered, c);
        assert!(matches!(first.recv_blocking(), Ok(Delivery::Applied(_))));
        assert!(matches!(latest.unwrap().recv_blocking(), Ok(Delivery::Applied(_))));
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
        forward(requests, &mirror.pending, &mirror.alive, |_| delivery(Some(&declined)));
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
        forward(requests, &mirror.pending, &mirror.alive, |_| delivery(Some(&applied)));
        assert_eq!(reply.recv_blocking(), Ok(Delivery::Applied(settings)));
    }

    #[test]
    fn offline_studio_saves_immediately_and_can_reconnect() {
        let (mirror, requests) = fixture(false);
        let queued = mirror.queue(Arc::default(), Arc::default()).unwrap();
        assert!(queued.offline, "Studio saves this edit itself at once");
        mirror.requests.close();
        forward(requests, &mirror.pending, &mirror.alive, |_| Delivery::Applied(Vec::new()));
        assert!(mirror.alive.load(Ordering::Relaxed));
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
        forward(requests, &mirror.pending, &mirror.alive, |_| delivery(Some(&declined)));
        assert_eq!(
            queued.reply.recv_blocking(),
            Ok(Delivery::Partial {
                applied: Vec::new(),
                declined: vec!["bars.main.height".into()]
            })
        );
    }

    #[test]
    fn stopped_worker_falls_back_to_local_persistence() {
        let (mirror, requests) = fixture(true);
        drop(requests);
        assert!(queue(&mirror, &ShellConfig::default(), &ShellConfig::default()).is_none());
        assert!(mirror.pending.lock().unwrap().is_none());
    }
}
