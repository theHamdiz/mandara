//! Background update checks (`updates.self_check`): Mandara itself, with
//! `updates.plugins` marketplace plugins and, with `apps.skwir`, `apps.playhead` and `apps.con`, the copies
//! of skwir (Mandara's Files app) Mandara installed. The checks reuse their
//! cached answer for `updates.check_interval_hours`, so this ticks often
//! but asks GitHub rarely; each new version is announced once with a
//! regular notification (quiet modes apply). Installing happens in Studio
//! → About or with `mandara update apply`.

use std::time::Duration;

use gpui::App;
use mandara_i18n::{t, tf};
use mandara_services::self_update::{self as su, bundled::Bundled, plugins};

use crate::state::config;

/// First check after startup (out of the way of session start).
const STARTUP_DELAY: Duration = Duration::from_secs(120);
/// How often the cache is consulted.
const TICK: Duration = Duration::from_secs(30 * 60);

/// The wait before the next look, after `failures` checks in a row that
/// didn't get through: twice as long each time, at most the interval.
fn next_look(failures: u32, interval: Duration) -> Duration {
    TICK.saturating_mul(1u32.checked_shl(failures).unwrap_or(u32::MAX)).min(interval.max(TICK))
}

fn notify(summary: String, body: String, cx: &mut App) {
    crate::plugins::notifications::send(cx, mandara_services::NotificationCommand::Post { app: t("Mandara updates").into(), icon: "download".into(), summary, body });
}

pub fn init(cx: &mut App) {
    cx.spawn(async move |cx| {
        cx.background_executor().timer(STARTUP_DELAY).await;
        let mut failures = 0u32;
        loop {
            let mut wait = TICK;
            let (updates, apps) = cx.update(|cx| {
                let snapshot = config(cx).read(cx).snapshot();
                (snapshot.updates.clone(), Bundled::ALL.into_iter().filter(|app| app.enabled(&snapshot.apps)).collect::<Vec<_>>())
            });
            if updates.self_check && !mandara_services::offline::is_offline() {
                let interval = updates.interval();
                let with_plugins = updates.plugins;
                let task = cx.background_executor().spawn(async move {
                    let shell = su::check(false, interval).inspect_err(|e| tracing::debug!("update check: {e}"));
                    let plugins = if with_plugins { plugins::check_all(false, interval).inspect_err(|e| tracing::debug!("plugin update check: {e}")) } else { Ok(Vec::new()) };
                    // Only a copy Mandara installed is checked here (Studio offers
                    // the first install); switched off, nothing is asked.
                    let mut failed = shell.is_err() || plugins.is_err();
                    let mut app_updates = Vec::new();
                    for which in apps.into_iter().filter(|which| which.installed().is_some()) {
                        let app = which.app();
                        match app.check(&which.status(true), false, interval) {
                            Ok(Some(u)) if u.available && app.first_announcement(&u) => app_updates.push((app, u)),
                            Ok(_) => {}
                            Err(e) => {
                                tracing::debug!("{} update check: {e}", which.key());
                                failed = true;
                            }
                        }
                    }
                    let shell = shell.ok().filter(|i| i.available && su::first_shell_announcement(&i.latest));
                    let plugins: Vec<_> = plugins.unwrap_or_default().into_iter().filter(|u| u.available && plugins::first_announcement(u)).collect();
                    (shell, plugins, app_updates, failed)
                });
                let (shell, plugin_updates, app_updates, failed) = task.await;
                failures = if failed { failures.saturating_add(1) } else { 0 };
                wait = next_look(failures, interval);
                cx.update(|cx| {
                    if let Some(info) = shell {
                        let size = match (info.download_size(false), info.full_size()) {
                            (Some(d), Some(f)) if info.patch.is_some() => tf("Smart update: {patch} instead of {full}", &[("patch", &su::human_size(d)), ("full", &su::human_size(f))]),
                            (_, Some(f)) => tf("Full update: {size} (no patch from your version)", &[("size", &su::human_size(f))]),
                            _ => String::new(),
                        };
                        let body = if size.is_empty() { t("Install it from Studio → About.").to_string() } else { format!("{size}. {}", t("Install it from Studio → About.")) };
                        notify(tf("Mandara {version} is available", &[("version", &info.latest)]), body, cx);
                    }
                    for u in plugin_updates {
                        notify(tf("{plugin} {version} is available", &[("plugin", &u.id), ("version", &u.latest_version())]), t("Update it from Studio → Plugins.").to_string(), cx);
                    }
                    for (app, u) in app_updates {
                        notify(tf("{plugin} {version} is available", &[("plugin", &app.name), ("version", &u.release.version)]), t("Install it from Studio → About.").to_string(), cx);
                    }
                });
            }
            cx.background_executor().timer(wait).await;
        }
    })
    .detach();
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn checks_that_fail_wait_longer_each_time() {
        let interval = Duration::from_secs(12 * 60 * 60);
        assert_eq!(next_look(0, interval), TICK);
        assert_eq!(next_look(1, interval), TICK * 2);
        assert_eq!(next_look(3, interval), TICK * 8);
        for failures in [5, 31, 32, u32::MAX] {
            assert_eq!(next_look(failures, interval), interval);
        }
        assert_eq!(next_look(4, Duration::ZERO), TICK);
    }
}
