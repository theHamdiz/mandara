//! Once per version, on the shell's start: when Mandara Login is the login
//! screen and still runs an older copy of Mandara (an update couldn't ask
//! for the password, or happened before updates refreshed it), one
//! notification says so, and its "Update login screen" action runs the
//! same refresh as every update ([`mandara_greeter::refresh`]).
//!
//! Everything runs on one short-lived background thread after the shell
//! has settled: reading `/etc`, comparing the binaries and the password
//! prompt never touch the UI thread. Development builds never offer it.

use std::time::Duration;

use mandara_greeter::refresh::{self, Outcome};
use mandara_i18n::t;

/// How long after the shell starts the check runs (the desktop first).
const DELAY: Duration = Duration::from_secs(20);
/// Studio's Login page, which offers the refresh again.
const STUDIO_PAGE: &str = "Login screen";

/// Starts the one-time check.
pub fn start() {
    let spawned = std::thread::Builder::new().name("mandara-login-copy".into()).spawn(|| {
        std::thread::sleep(DELAY);
        let version = mandara_version::version();
        let Some(exe) = refresh::offer_due(version) else { return };
        let clicked = mandara_services::desktop_notify::post_with_action(
            t("Mandara Shell"),
            "system-software-update",
            t("The login screen runs an older copy of Mandara"),
            t("Update it so signing in and out stays smooth. Your password is asked once."),
            t("Update login screen"),
        );
        if mandara_services::runtime::block_on(clicked.recv()) != Ok(true) {
            return;
        }
        // Done is the prompt closing; a failure says why and leads to the
        // Login page's "Update login screen" to try again.
        if let Outcome::Failed(why) = refresh::refresh(&exe, version, true) {
            let open = mandara_services::desktop_notify::post_with_action(t("Mandara Shell"), "dialog-warning", t("The login screen wasn't updated"), &why, t("Open Studio"));
            if mandara_services::runtime::block_on(open.recv()) == Ok(true) {
                crate::spawn_studio(Some(STUDIO_PAGE.into()));
            }
        }
    });
    if let Err(e) = spawned {
        tracing::debug!("login screen check: {e}");
    }
}
