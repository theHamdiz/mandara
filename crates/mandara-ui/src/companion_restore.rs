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
//! notification it posted itself. Nothing is downloaded for a feature not
//! in use.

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

thread_local! {
    /// Companions an Install action is installing now (one at a time each).
    static INSTALLING: Cell<Wanted> = const { Cell::new(Wanted::NONE) };
    /// The shell's own notifications that offer to install a companion.
    static OFFERS: RefCell<Offers> = RefCell::default();
}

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

    /// The companion the action `key` of notification `id` installs, when
    /// that notification is the shell's offer for it and still there
    /// (`alive`); the offer is answered then. `None`: it isn't one.
    fn take(&mut self, id: u32, key: &str, alive: impl Fn(u32) -> bool) -> Option<&'static Companion> {
        self.0.retain(|&(i, _)| alive(i));
        let companion = companions::install_action_target(key)?;
        let at = self.0.iter().position(|&(i, c)| i == id && c.id == companion.id)?;
        Some(self.0.swap_remove(at).1)
    }
}

pub fn init(cx: &mut App) {
    cx.spawn(async move |cx: &mut AsyncApp| {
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
    let command = NotificationCommand::PostActions { app: t("Mandara updates").into(), icon: "download".into(), summary, body, actions };
    let reply = cx.update(|cx| hub(cx).read(cx).notification_service.clone())?.request(command);
    let id = posted_id(&reply.recv().await.ok()?.ok()?)?;
    if let Some(companion) = offer {
        OFFERS.with_borrow_mut(|o| o.offer(id, companion));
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
    let Some(companion) = OFFERS.with_borrow_mut(|o| o.take(id, key, |i| items.iter().any(|n| n.id == i))) else {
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

    use super::{Offers, posted_id};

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

    #[test]
    fn a_post_is_known_by_the_id_the_service_answers() {
        assert_eq!(posted_id("posted 42"), Some(42));
        assert_eq!(posted_id("posted"), None);
        assert_eq!(posted_id("configured"), None);
    }
}
