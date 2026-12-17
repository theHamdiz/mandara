//! The running shell couldn't apply some of Studio's changes: it is older
//! than this Studio and doesn't know those values yet
//! (`mandara_ui::state::Delivery::Partial`). Once Studio saved them, this
//! says so on every page until a restarted shell answers.

use std::sync::atomic::{AtomicBool, Ordering};
use std::time::{Duration, Instant};

use gpui::{AnyElement, App, IntoElement, ParentElement, StatefulInteractiveElement as _, Styled, div, px};
use mandara_i18n::{t, tf};
use mandara_theme::MandaraPalette;

use super::{compositor_page, grouped};
use crate::tokens::*;

/// The notice, when the shell left anything out.
pub(super) fn notice(p: &MandaraPalette, cx: &App) -> Option<AnyElement> {
    let declined = cx.try_global::<mandara_ui::state::ShellDeclined>()?;
    if declined.0.is_empty() {
        return None;
    }
    let settings = declined.0.join(", ");
    let restart = compositor_page::button("shell-declined-restart", "refresh", t("Restart shell"), true, p)
        .on_click(|_, _, cx| restart_shell(cx));
    let rows = vec![
        grouped::notice_row(
            "alert",
            p.warning_amber,
            t("The running shell is older than Studio"),
            tf(
                "It couldn't apply {settings}, so it keeps their current values for now. Studio saved them, and they take effect when the shell restarts.",
                &[("settings", &settings)],
            ),
            p,
        ),
        div()
            .px(px(GROUP_ROW_PAD_X_PX))
            .py(px(GROUP_ROW_PAD_Y_PX))
            .flex()
            .justify_end()
            .child(restart)
            .into_any_element(),
    ];
    Some(grouped::group(rows, false, p).into_any_element())
}

/// How long a restarted shell has to answer before the notice stays up.
const RESTART_ANSWER: Duration = Duration::from_secs(30);
/// How often Studio asks whether the new shell is up.
const RESTART_POLL: Duration = Duration::from_millis(250);

/// Set while a restart from Studio runs, so clicks don't stack restarts.
static RESTARTING: AtomicBool = AtomicBool::new(false);

/// Restarts the running shell into the saved settings: Studio saves its
/// pending changes first, and forgets the settings the old shell declined
/// only once a new shell answers. Until then (or when it never does), the
/// notice stays.
pub(super) fn restart_shell(cx: &mut App) {
    let Some(ipc) = cx.try_global::<crate::perf::ShellIpc>().cloned() else {
        return;
    };
    let link = cx.try_global::<crate::perf::ShellLink>().cloned();
    if RESTARTING.swap(true, Ordering::AcqRel) {
        return;
    }
    let saved = mandara_ui::state::save_now(cx);
    cx.spawn(async move |cx| {
        if let Err(error) = saved.await {
            tracing::warn!("Studio couldn't save before restarting the shell, so it keeps running: {error}");
            RESTARTING.store(false, Ordering::Release);
            return;
        }
        let (done, answered) = async_channel::bounded(1);
        let waiting = std::thread::Builder::new().name("mandara-restart".into()).spawn(move || {
            let pid = || link.as_ref().and_then(|link| (link.0)());
            let restart = || (ipc.0)(vec!["restart".into()]);
            let _ = done.send_blocking(restart_and_wait(restart, pid, RESTART_ANSWER, RESTART_POLL));
        });
        let replaced = waiting.is_ok() && answered.recv().await == Ok(true);
        RESTARTING.store(false, Ordering::Release);
        if replaced {
            cx.update(mandara_ui::state::clear_shell_declined);
        }
    })
    .detach();
}

/// Restarts the shell and waits up to `wait` for a new one to answer: a
/// process other than the one that answered before.
fn restart_and_wait(
    restart: impl FnOnce() -> Result<(), String>,
    pid: impl Fn() -> Option<u32>,
    wait: Duration,
    poll: Duration,
) -> bool {
    let before = pid();
    if let Err(error) = restart() {
        tracing::warn!("restarting the shell failed: {error}");
        return false;
    }
    let deadline = Instant::now() + wait;
    while Instant::now() < deadline {
        std::thread::sleep(poll);
        if replaced(before, pid()) {
            return true;
        }
    }
    false
}

/// A shell answers, and not the one that answered before the restart.
fn replaced(before: Option<u32>, now: Option<u32>) -> bool {
    now.is_some() && now != before
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::cell::RefCell;

    const SOON: Duration = Duration::from_millis(1);

    fn answers(pids: &[Option<u32>]) -> impl Fn() -> Option<u32> {
        let left = RefCell::new(pids.iter().copied());
        move || left.borrow_mut().next().flatten()
    }

    /// The notice goes once a new shell answers, not when the old one still
    /// does or none does yet.
    #[test]
    fn only_a_new_shell_counts_as_restarted() {
        let pids = [Some(10), Some(10), None, Some(11)];
        assert!(restart_and_wait(|| Ok(()), answers(&pids), Duration::from_secs(5), SOON));
        let still_old = [Some(10), Some(10), Some(10), Some(10)];
        assert!(!restart_and_wait(|| Ok(()), answers(&still_old), Duration::from_millis(20), SOON));
        let none_back = [Some(10), None, None];
        assert!(!restart_and_wait(|| Ok(()), answers(&none_back), Duration::from_millis(20), SOON));
        // None answered before: any shell that answers now is new.
        assert!(replaced(None, Some(10)));
    }

    #[test]
    fn a_failed_restart_keeps_the_notice() {
        let pids = [Some(10), Some(11)];
        assert!(!restart_and_wait(|| Err("no shell".into()), answers(&pids), Duration::from_secs(5), SOON));
    }
}
