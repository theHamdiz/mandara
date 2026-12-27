//! Mandara's icon set, set up by itself once: the first start with a
//! version that has it installs Colloid where it is missing and uses it,
//! unless you chose an icon theme in Mandara. Later starts and updates
//! leave your icons alone ([`mandara_services::icons::standard`]).

use std::sync::atomic::AtomicBool;
use std::time::Duration;

use gpui::App;
use mandara_i18n::{t, tf};
use mandara_services::icons::standard;

/// The waits before each try: the session starts first, and a network that
/// comes up late gets a second chance. The next start tries again.
const TRIES: [Duration; 2] = [Duration::from_secs(20), Duration::from_secs(300)];

fn offered(cx: &App) -> bool {
    crate::state::config(cx).read(cx).get().appearance.icons_offered
}

/// Whether you chose an icon theme in Mandara.
fn chosen(cx: &App) -> bool {
    crate::state::config(cx).read(cx).get().appearance.icon_theme.as_deref().is_some_and(|theme| !theme.trim().is_empty())
}

pub fn init(cx: &mut App) {
    if offered(cx) {
        return;
    }
    if chosen(cx) {
        settle(cx);
        return;
    }
    cx.spawn(async move |cx| {
        // Already on this computer: used right away.
        for wait in std::iter::once(Duration::ZERO).chain(TRIES) {
            cx.background_executor().timer(wait).await;
            let download = !wait.is_zero();
            // Set up or chosen meanwhile, by the installer or in Studio.
            if cx.update(|cx| offered(cx) || chosen(cx)) {
                break;
            }
            let ready = cx
                .background_executor()
                .spawn(async move {
                    if !download {
                        return standard::installed();
                    }
                    standard::ensure(&|_| {}, &AtomicBool::new(false)).inspect_err(|error| tracing::warn!("installing the {} icons: {error}", standard::name())).is_ok()
                })
                .await;
            if ready {
                break;
            }
        }
        cx.update(|cx| {
            if !offered(cx) && (chosen(cx) || standard::installed()) {
                settle(cx);
            }
        });
    })
    .detach();
}

fn settle(cx: &mut App) {
    // Only a look that changes is worth a word.
    let before = crate::icon_theme::desktop_icon_theme();
    let mut changed = false;
    crate::state::update_config(cx, |cfg| changed = standard::settle(cfg));
    if !changed {
        return;
    }
    crate::icon_theme::refresh_files();
    if before.is_some_and(|theme| theme != standard::name()) {
        crate::plugins::notifications::send(
            cx,
            mandara_services::NotificationCommand::Post {
                app: t("Mandara").into(),
                icon: "grid".into(),
                summary: t("Mandara has new icons").into(),
                body: tf("They come from {theme} now. Choose others in Studio → Themes → Icons.", &[("theme", &standard::name())]),
            },
        );
    }
}
