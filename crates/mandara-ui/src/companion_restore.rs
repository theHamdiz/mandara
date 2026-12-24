//! The first start of each version: features in use get back the
//! companions they need. An update from a version that had the AI agent,
//! the wallpaper generator or Boot look built in leaves no companion for
//! them, so the shell looks once per version, off the UI thread, and
//! installs what a feature in use is missing when Mandara manages itself
//! ([`companions::restore_missing`]); a package-managed install is told to
//! bring it with its package. A notice counts as done only once it was
//! shown, so one the notification service couldn't take is looked at again
//! at the next start. A failure posts one notification with an Install
//! action, which the shell answers here ([`install`]), and only for a
//! notification it posted itself; those offers are kept in the cache folder
//! ([`OFFERS_FILE`]), so a notification kept in the history across a
//! restart still installs. Nothing is downloaded for a feature not in use.

use std::cell::{Cell, RefCell};
use std::time::Duration;

use gpui::{App, AsyncApp};
use mandara_i18n::t;
use mandara_services::NotificationCommand;
use mandara_services::self_update::companions::{self, Asked, Companion, Wanted};

use crate::hub::hub;
use crate::state::config;

/// How long after startup the check runs (out of the way of session start,
/// soon enough that a scheduled run rarely finds its companion missing).
const STARTUP_DELAY: Duration = Duration::from_secs(20);

/// The start of the notification service's answer to a post (`posted <id>`).
const POSTED_PREFIX: &str = "posted ";

/// Where the shell's offers ([`Offers`]) are kept in the cache folder: the
/// notification history outlives the shell, and its Install button with it.
/// An id alone doesn't name the shell's notification after a restart (the
/// service goes on from the highest id kept, so a dismissed offer's id comes
/// back for another app's notification): an offer is answered only on a
/// notification the shell posted itself ([`shells_own`]), and the restored
/// ones whose notification is gone are dropped once the history is in.
const OFFERS_FILE: &str = "companions-offered.json";

thread_local! {
    /// Companions an Install action is installing now (one at a time each).
    static INSTALLING: Cell<Wanted> = const { Cell::new(Wanted::NONE) };
    /// The shell's own notifications that offer to install a companion.
    static OFFERS: RefCell<Offers> = RefCell::default();
    /// How many times the offers were handed to be kept ([`keep_offers`]).
    static OFFERS_GENERATION: Cell<u64> = const { Cell::new(0) };
    /// Waits for the notification history to come in before the restored
    /// offers whose notification is gone are dropped ([`drop_gone_offers`]).
    static WAITING_FOR_HISTORY: RefCell<Option<gpui::Subscription>> = const { RefCell::new(None) };
}

/// The latest generation of the offers written to [`OFFERS_FILE`]: a write
/// that finishes late never replaces a newer one ([`in_order`]).
static OFFERS_WRITTEN: std::sync::Mutex<u64> = std::sync::Mutex::new(0);

/// The shell's own notifications that offer to install a companion, by id:
/// an Install action is answered only for one of these, never for another
/// app's notification or a command that names some other id. At most one
/// per companion (a newer offer replaces the older), each dropped once
/// answered or gone.
#[derive(Default)]
struct Offers(Vec<(u32, &'static Companion)>);

impl Offers {
    /// Notification `id`, just posted, offers to install `companion`.
    fn offer(&mut self, id: u32, companion: &'static Companion) {
        self.0.retain(|(_, c)| c.id != companion.id);
        self.0.push((id, companion));
    }

    /// The offers as kept in [`OFFERS_FILE`]: `[id, companion id]` pairs.
    fn to_json(&self) -> Vec<u8> {
        let pairs: Vec<(u32, &str)> = self.0.iter().map(|&(id, c)| (id, c.id)).collect();
        serde_json::to_vec(&pairs).unwrap_or_default()
    }

    /// [`Self::to_json`] read back; a companion this version doesn't know,
    /// or a file it can't read, offers nothing.
    fn from_json(bytes: &[u8]) -> Offers {
        let pairs: Vec<(u32, String)> = serde_json::from_slice(bytes).unwrap_or_default();
        let mut offers = Offers::default();
        for (id, companion) in pairs {
            if let Some(c) = companions::find(&companion) {
                offers.offer(id, c);
            }
        }
        offers
    }

    /// An offer of an earlier run, read back: kept unless one for its
    /// companion was posted since (that one is newer).
    fn restore(&mut self, id: u32, companion: &'static Companion) {
        if !self.0.iter().any(|(_, c)| c.id == companion.id) {
            self.0.push((id, companion));
        }
    }

    /// Drops the offers whose notification isn't the shell's own one still
    /// there (`alive`); whether any went.
    fn keep_alive(&mut self, alive: impl Fn(u32) -> bool) -> bool {
        let before = self.0.len();
        self.0.retain(|&(i, _)| alive(i));
        self.0.len() != before
    }

    /// The companion the action `key` of notification `id` installs, when
    /// that notification is the shell's offer for it and still there
    /// (`alive`: also the shell's own); the offer is answered then. `None`:
    /// it isn't one.
    fn take(&mut self, id: u32, key: &str, alive: impl Fn(u32) -> bool) -> Option<&'static Companion> {
        self.keep_alive(&alive);
        let companion = companions::install_action_target(key)?;
        let at = self.0.iter().position(|&(i, c)| i == id && c.id == companion.id)?;
        Some(self.0.swap_remove(at).1)
    }
}

/// Whether notification `id` is in `items` and the shell posted it itself
/// (never another app's, whatever id or action key it has).
fn shells_own(items: &[mandara_services::Notification], id: u32) -> bool {
    items.iter().any(|n| n.id == id && n.own)
}

/// [`OFFERS_FILE`] in the cache folder.
fn offers_file() -> std::path::PathBuf {
    mandara_config::paths::cache_dir().join(OFFERS_FILE)
}

/// Keeps the offers as they are now ([`OFFERS_FILE`]), off the UI thread;
/// none left removes the file. Writes land in the order they were asked
/// for: one that finishes after a newer one is dropped ([`in_order`]).
fn keep_offers(cx: &App) {
    let (json, none) = OFFERS.with_borrow(|o| (o.to_json(), o.0.is_empty()));
    let generation = OFFERS_GENERATION.with(|g| {
        g.set(g.get() + 1);
        g.get()
    });
    cx.background_executor()
        .spawn(async move {
            in_order(&OFFERS_WRITTEN, generation, || {
                let file = offers_file();
                let kept = if none {
                    std::fs::remove_file(&file).or_else(|e| if e.kind() == std::io::ErrorKind::NotFound { Ok(()) } else { Err(e) }).map_err(|e| e.to_string())
                } else {
                    mandara_config::write_atomic(&file, &json).map_err(|e| e.to_string())
                };
                if let Err(e) = kept {
                    tracing::warn!("the offers to install companions couldn't be kept: {e}");
                }
            });
        })
        .detach();
}

/// Runs `write`, generation `generation` of a file whose latest written
/// generation is `written`, unless a newer one was written already; one at
/// a time. Whether it ran.
fn in_order(written: &std::sync::Mutex<u64>, generation: u64, write: impl FnOnce()) -> bool {
    let mut last = written.lock().unwrap_or_else(std::sync::PoisonError::into_inner);
    if generation <= *last {
        return false;
    }
    write();
    *last = generation;
    true
}

/// Drops the offers whose notification `notifications` no longer holds as
/// the shell's own, once its saved history is in; `None` until then (an
/// empty list before the first snapshot says nothing), else whether any
/// went.
fn gone_offers(offers: &mut Offers, notifications: &mandara_services::NotificationsState) -> Option<bool> {
    notifications.loaded.then(|| offers.keep_alive(|i| shells_own(&notifications.items, i)))
}

/// [`gone_offers`] on the shell's offers and the hub's notifications,
/// keeping the offers when any went; whether the history was in.
fn drop_gone_offers(cx: &mut App) -> bool {
    let hub = hub(cx);
    let Some(dropped) = OFFERS.with_borrow_mut(|o| gone_offers(o, &hub.read(cx).notifications)) else { return false };
    if dropped {
        keep_offers(cx);
    }
    true
}

pub fn init(cx: &mut App) {
    cx.spawn(async move |cx: &mut AsyncApp| {
        // The offers of an earlier run whose notifications may still be in
        // the history, read off the UI thread: answered as if posted now.
        if let Ok(bytes) = cx.background_executor().spawn(async { std::fs::read(offers_file()) }).await {
            let restored = Offers::from_json(&bytes);
            OFFERS.with_borrow_mut(|o| restored.0.into_iter().for_each(|(id, c)| o.restore(id, c)));
        }
        // A restored offer whose notification is gone (dismissed or cleared
        // before the restart) goes with it, once the history is in: now, or
        // when it comes.
        cx.update(|cx| {
            if !drop_gone_offers(cx) {
                let waiting = cx.observe(&hub(cx), |_, cx| {
                    if drop_gone_offers(cx) {
                        cx.defer(|_| drop(WAITING_FOR_HISTORY.take()));
                    }
                });
                WAITING_FOR_HISTORY.set(Some(waiting));
            }
        });
        cx.background_executor().timer(STARTUP_DELAY).await;
        let wanted = cx.update(|cx| companions::wanted_by(config(cx).read(cx).get()));
        let notices = cx.background_executor().spawn(async move { companions::restore_missing(wanted) }).await;
        let mut shown = Vec::new();
        for notice in &notices {
            let Some((summary, body)) = notice.message() else { continue };
            let offer = notice.action().map(|_| notice.companion());
            if post(summary, body, offer, cx).await.is_some() {
                shown.push(notice.companion());
            } else {
                tracing::warn!("the notice about {} couldn't be shown; it is tried again at the next start", notice.companion().binary);
            }
        }
        if !shown.is_empty() {
            cx.background_executor().spawn(async move { shown.into_iter().for_each(companions::notice_shown) }).await;
        }
    })
    .detach();
}

/// Posts a notification of the shell's own, offering to install `offer`
/// when given. Its id once the notification service took it; `None` when it
/// couldn't.
async fn post(summary: String, body: String, offer: Option<&'static Companion>, cx: &mut AsyncApp) -> Option<u32> {
    let actions = offer.map(companions::install_action).into_iter().collect();
    let command = NotificationCommand::PostActions { app: t("Mandara updates").into(), icon: "download".into(), summary, body, note: String::new(), whole: false, actions };
    let reply = cx.update(|cx| hub(cx).read(cx).notification_service.clone())?.request(command);
    let id = posted_id(&reply.recv().await.ok()?.ok()?)?;
    if let Some(companion) = offer {
        OFFERS.with_borrow_mut(|o| o.offer(id, companion));
        cx.update(|cx| keep_offers(cx));
    }
    Some(id)
}

/// The id in the notification service's answer to a post.
fn posted_id(answer: &str) -> Option<u32> {
    answer.strip_prefix(POSTED_PREFIX)?.parse().ok()
}

/// Answers the action `key` of notification `id` when it is an Install
/// action ([`companions::install_action`]) of an offer the shell posted
/// itself and still shows; any other is ignored. Installs that companion off
/// the UI thread through the verified path, only while a feature in use
/// needs it and it is missing or isn't the running shell's release
/// ([`companions::install_asked`]), and says how it went.
pub fn install(id: u32, key: &str, cx: &mut App) {
    if companions::install_action_target(key).is_none() {
        return;
    }
    let hub = hub(cx);
    let items = &hub.read(cx).notifications.items;
    let taken = OFFERS.with_borrow_mut(|o| o.take(id, key, |i| shells_own(items, i)));
    keep_offers(cx);
    let Some(companion) = taken else {
        tracing::warn!("ignored {key} on notification {id}: the shell didn't offer it there");
        return;
    };
    let busy = INSTALLING.with(Cell::get);
    if busy.contains(companion) {
        return;
    }
    let wanted = companions::wanted_by(config(cx).read(cx).get());
    INSTALLING.with(|i| i.set(busy.with(companion)));
    cx.spawn(async move |cx: &mut AsyncApp| {
        let result = cx.background_executor().spawn(async move { companions::install_asked(companion, wanted) }).await;
        INSTALLING.with(|i| i.set(i.get().without(companion)));
        let (summary, body, offer) = match result {
            Ok(Asked::NotWanted) => {
                tracing::info!("{} wasn't installed from its notification: no feature in use needs it", companion.binary);
                return;
            }
            Ok(Asked::Current(path) | Asked::Installed(path)) => {
                tracing::info!("{} is installed, from its notification", path.display());
                let (summary, body) = companions::installed_message(companion);
                (summary, body, None)
            }
            Err(e) => {
                tracing::warn!("{} couldn't be installed from its notification: {e}", companion.binary);
                let (summary, body) = companions::failed_message(companion, &e);
                (summary, body, Some(companion))
            }
        };
        post(summary, body, offer, cx).await;
    })
    .detach();
}

#[cfg(test)]
mod tests {
    use mandara_plugins::PluginRegistry;
    use mandara_services::self_update::companions::{self, AGENT, BOOT_LOOK, WALLGEN};

    use super::{Offers, gone_offers, in_order, posted_id, shells_own};

    /// The services decide which plugins are on without the registry (the
    /// updater and the CLI have none): for the wallpaper generator and Boot
    /// look that is exactly what the registry decides.
    #[test]
    fn plugins_in_use_agree_with_the_registry() {
        let mut registry = PluginRegistry::default();
        crate::plugins::register_builtin(&mut registry);
        let ids = [mandara_config::wallgen::WALLGEN_ID, crate::plugins::boot_look::ID];
        let tables = ["", "enabled = ['wallpaper-generator', 'boot-look']", "enabled = ['boot-look']\ndisabled = ['boot-look']", "enabled = ['wallpaper-generator']\nremoved = ['wallpaper-generator']", "disabled = ['wallpaper-generator']"];
        for table in tables {
            let plugins: mandara_config::PluginsConfig = toml::from_str(table).unwrap();
            for id in ids {
                assert_eq!(companions::opt_in_plugin_on(&plugins, id), registry.is_enabled(id, &plugins), "{id} with {table:?}");
            }
        }
    }

    /// An Install action is answered only on the notification the shell
    /// posted for that companion, once, and while it is still there: never
    /// for another app's notification, another companion's key, or an id a
    /// command makes up.
    #[test]
    fn only_the_shells_own_offer_answers_an_install_action() {
        let key = |c: &companions::Companion| companions::install_action(c).0;
        let alive = |_| true;
        let mut offers = Offers::default();
        offers.offer(7, &AGENT);
        offers.offer(8, &WALLGEN);
        assert_eq!(offers.take(9, &key(&AGENT), alive), None, "another notification");
        assert_eq!(offers.take(7, &key(&WALLGEN), alive), None, "another companion's key");
        assert_eq!(offers.take(7, "default", alive), None);
        assert_eq!(offers.take(7, &key(&AGENT), alive).map(|c| c.id), Some("agent"));
        assert_eq!(offers.take(7, &key(&AGENT), alive), None, "answered once");
        // A newer offer replaces the older, and a dismissed one is gone.
        offers.offer(10, &WALLGEN);
        assert_eq!(offers.take(8, &key(&WALLGEN), alive), None);
        offers.offer(11, &BOOT_LOOK);
        assert_eq!(offers.take(11, &key(&BOOT_LOOK), |i| i != 11), None, "dismissed");
        assert_eq!(offers.0.len(), 1, "only the live offer is kept");
        assert_eq!(offers.take(10, &key(&WALLGEN), alive).map(|c| c.id), Some("wallgen"));
        assert!(offers.0.is_empty());
    }

    /// The offers outlive the shell: read back after a restart, the same
    /// notification's Install action is answered, and only that one.
    #[test]
    fn an_offer_is_answered_after_a_restart() {
        let key = |c: &companions::Companion| companions::install_action(c).0;
        let mut offers = Offers::default();
        offers.offer(7, &AGENT);
        offers.offer(8, &WALLGEN);
        let mut again = Offers::from_json(&offers.to_json());
        assert_eq!(again.take(9, &key(&AGENT), |_| true), None, "another notification");
        assert_eq!(again.take(7, &key(&AGENT), |_| true).map(|c| c.id), Some("agent"));
        assert_eq!(again.take(8, &key(&WALLGEN), |_| true).map(|c| c.id), Some("wallgen"));
        assert!(Offers::from_json(br#"[[3, "not-a-companion"]]"#).0.is_empty(), "an unknown companion offers nothing");
        assert!(Offers::from_json(b"garbage").0.is_empty());
    }

    /// An offer dismissed before a restart is not answered on another
    /// app's notification that got its id back, even with the same action
    /// key; the shell's own notification with it still is.
    #[test]
    fn a_restored_offer_answers_only_the_shells_own_notification() {
        let key = |c: &companions::Companion| companions::install_action(c).0;
        let note = |id: u32, own: bool| mandara_services::Notification { id, own, actions: vec![(key(&AGENT), "Open".into())], ..Default::default() };
        let mut saved = Offers::default();
        saved.offer(12, &AGENT);
        // Restarted: id 12 now belongs to another app.
        let history = [note(12, false)];
        let mut offers = Offers::from_json(&saved.to_json());
        assert_eq!(offers.take(12, &key(&AGENT), |i| shells_own(&history, i)), None, "another app's notification");
        assert!(offers.0.is_empty(), "and the offer is dropped");
        let mut offers = Offers::from_json(&saved.to_json());
        assert!(offers.keep_alive(|i| shells_own(&history, i)), "dropped once the history is in");
        assert!(offers.0.is_empty());
        // The shell's own notification, kept across the restart: answered.
        let history = [note(12, true)];
        let mut offers = Offers::from_json(&saved.to_json());
        assert!(!offers.keep_alive(|i| shells_own(&history, i)));
        assert_eq!(offers.take(12, &key(&AGENT), |i| shells_own(&history, i)).map(|c| c.id), Some("agent"));
        // A newer offer of this run wins over a restored one.
        let mut offers = Offers::default();
        offers.offer(20, &AGENT);
        offers.restore(12, &AGENT);
        assert_eq!(offers.0.iter().map(|&(i, _)| i).collect::<Vec<_>>(), [20]);
    }

    /// Restored offers are checked against the history only once it is
    /// in: the empty list before the first snapshot drops none of them.
    #[test]
    fn gone_offers_wait_for_the_history() {
        let mut offers = Offers::default();
        offers.offer(12, &AGENT);
        let mut state = mandara_services::NotificationsState::default();
        assert_eq!(gone_offers(&mut offers, &state), None, "not in yet");
        assert_eq!(offers.0.len(), 1, "kept until then");
        state.loaded = true;
        assert_eq!(gone_offers(&mut offers, &state), Some(true), "in, and its notification is gone");
        assert!(offers.0.is_empty());
    }

    /// Writes of the offers land in order: one that finishes after a newer
    /// one is dropped.
    #[test]
    fn offer_writes_land_in_order() {
        let written = std::sync::Mutex::new(0);
        let ran = std::cell::Cell::new(Vec::new());
        let write = |g: u64| {
            let mut v = ran.take();
            v.push(g);
            ran.set(v);
        };
        assert!(in_order(&written, 2, || write(2)));
        assert!(!in_order(&written, 1, || write(1)), "older than what is written");
        assert!(!in_order(&written, 2, || write(2)), "written already");
        assert!(in_order(&written, 3, || write(3)));
        assert_eq!(ran.take(), [2, 3]);
    }

    #[test]
    fn a_post_is_known_by_the_id_the_service_answers() {
        assert_eq!(posted_id("posted 42"), Some(42));
        assert_eq!(posted_id("posted"), None);
        assert_eq!(posted_id("configured"), None);
    }
}
