//! The first start of each version: features in use get back the
//! companions they need. An update from a version that had the AI agent,
//! the wallpaper generator or Boot look built in leaves no companion for
//! them, so the shell looks once per version, off the UI thread, and
//! installs what a feature in use is missing when Mandara manages itself
//! ([`companions::restore_missing`]); a package-managed install is told to
//! bring it with its package. A failure posts one notification with an
//! Install action, which the shell answers here ([`install`]). Nothing is
//! downloaded for a feature not in use.

use std::cell::Cell;
use std::time::Duration;

use gpui::App;
use mandara_i18n::t;
use mandara_services::NotificationCommand;
use mandara_services::self_update::companions::{self, Wanted};

use crate::state::config;

/// How long after startup the check runs (out of the way of session start,
/// soon enough that a scheduled run rarely finds its companion missing).
const STARTUP_DELAY: Duration = Duration::from_secs(20);

thread_local! {
    /// Companions an Install action is installing now (one at a time each).
    static INSTALLING: Cell<Wanted> = const { Cell::new(Wanted::NONE) };
}

pub fn init(cx: &mut App) {
    cx.spawn(async move |cx| {
        cx.background_executor().timer(STARTUP_DELAY).await;
        let wanted = cx.update(|cx| companions::wanted_by(config(cx).read(cx).get()));
        let notices = cx.background_executor().spawn(async move { companions::restore_missing(wanted) }).await;
        cx.update(|cx| {
            for notice in &notices {
                if let Some((summary, body)) = notice.message() {
                    post(summary, body, notice.action(), cx);
                }
            }
        });
    })
    .detach();
}

fn post(summary: String, body: String, action: Option<(String, String)>, cx: &mut App) {
    let actions = action.into_iter().collect();
    crate::plugins::notifications::send(cx, NotificationCommand::PostActions { app: t("Mandara updates").into(), icon: "download".into(), summary, body, actions });
}

/// Answers an Install action ([`companions::install_action`]) of one of
/// the shell's notifications: installs that companion off the UI thread
/// through the verified path and says how it went. `false`: the key isn't
/// one.
pub fn install(key: &str, cx: &mut App) -> bool {
    let Some(companion) = companions::install_action_target(key) else { return false };
    let busy = INSTALLING.with(Cell::get);
    if busy.contains(companion) {
        return true;
    }
    INSTALLING.with(|i| i.set(busy.with(companion)));
    cx.spawn(async move |cx| {
        let result = cx.background_executor().spawn(async move { companions::install(companion, &|_| {}) }).await;
        cx.update(|cx| {
            INSTALLING.with(|i| i.set(i.get().without(companion)));
            match result {
                Ok(path) => {
                    tracing::info!("installed {} from its notification", path.display());
                    let (summary, body) = companions::installed_message(companion);
                    post(summary, body, None, cx);
                }
                Err(e) => {
                    tracing::warn!("{} couldn't be installed from its notification: {e}", companion.binary);
                    let (summary, body) = companions::failed_message(companion, &e);
                    post(summary, body, Some(companions::install_action(companion)), cx);
                }
            }
        });
    })
    .detach();
    true
}

#[cfg(test)]
mod tests {
    use mandara_plugins::PluginRegistry;
    use mandara_services::self_update::companions;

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
}
