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
use mandara_ui::bidi::Bidi as _;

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
                "It couldn't apply {settings}, so it keeps their current values for now. Studio saved them to your settings file, which the shell reads again when it restarts.",
                &[("settings", &settings)],
            ),
            p,
        ),
        div()
            .px(px(GROUP_ROW_PAD_X_PX))
            .py(px(GROUP_ROW_PAD_Y_PX))
            .row()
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

/// How a restart from Studio goes.
#[derive(Debug, PartialEq)]
enum Restart {
    /// Nothing waits on it: the shell saves its own settings and restarts.
    Direct,
    /// The notice names declined settings: it goes once a new shell answers.
    Watched,
    /// A declined setting isn't saved yet: Studio saves first (no restart
    /// when that fails, or the new shell would start without it), then as
    /// [`Restart::Watched`].
    SavedFirst,
}

fn restart_plan(waiting: bool, shown: bool) -> Restart {
    match (waiting, shown) {
        (true, _) => Restart::SavedFirst,
        (false, true) => Restart::Watched,
        (false, false) => Restart::Direct,
    }
}

/// Restarts the running shell. When the old one declined settings, Studio
/// saves those first if it hasn't yet, and forgets them only once a new
/// shell answers that hasn't declined anything since. Until then (or when
/// none does), the notice stays.
pub(super) fn restart_shell(cx: &mut App) {
    let Some(ipc) = cx.try_global::<crate::perf::ShellIpc>().cloned() else {
        return;
    };
    let plan = restart_plan(mandara_ui::state::declined_waiting(cx), mandara_ui::state::declined_shown(cx));
    if plan == Restart::Direct {
        ipc.fire(vec!["restart".into()]);
        return;
    }
    let info = cx.try_global::<crate::perf::ShellInfo>().cloned();
    if RESTARTING.swap(true, Ordering::AcqRel) {
        return;
    }
    let saved = (plan == Restart::SavedFirst).then(|| mandara_ui::state::save_now(cx));
    cx.spawn(async move |cx| {
        let settled = settle(
            saved,
            || cx.update(|cx| (!mandara_ui::state::declined_waiting(cx)).then(|| mandara_ui::state::declined_generation(cx))),
            || cx.update(mandara_ui::state::save_now),
        )
        .await;
        let generation = match settled {
            Ok(generation) => generation,
            Err(error) => {
                tracing::warn!("Studio couldn't save what the shell declined, so the shell keeps running: {error}");
                RESTARTING.store(false, Ordering::Release);
                return;
            }
        };
        let (done, answered) = async_channel::bounded(1);
        let waiting = std::thread::Builder::new().name("mandara-restart".into()).spawn(move || {
            let identity = || info.as_ref().and_then(|info| (info.0)()).as_ref().and_then(crate::perf::shell_identity);
            let restart = || (ipc.0)(vec!["restart".into()]);
            let _ = done.send_blocking(restart_and_wait(restart, identity, RESTART_ANSWER, RESTART_POLL));
        });
        let replaced = waiting.is_ok() && answered.recv().await == Ok(true);
        RESTARTING.store(false, Ordering::Release);
        if replaced {
            cx.update(|cx| mandara_ui::state::clear_shell_declined(generation, cx));
        }
    })
    .detach();
}

/// Saves after the first one ends while more waits.
const RESAVES: usize = 3;

/// Waits for `saved` (Studio's save of what the shell declined), then saves
/// again while a setting declined meanwhile still waits for a save
/// (`settled` is `None`), up to [`RESAVES`] times: the restart must not run
/// before every declined setting is on disk. `Ok` with what `settled`
/// answered once nothing waits.
async fn settle<F: std::future::Future<Output = Result<(), String>>>(
    saved: Option<F>,
    mut settled: impl FnMut() -> Option<u64>,
    mut save: impl FnMut() -> F,
) -> Result<u64, String> {
    if let Some(saved) = saved {
        saved.await?;
    }
    for _ in 0..RESAVES {
        if let Some(generation) = settled() {
            return Ok(generation);
        }
        save().await?;
    }
    settled().ok_or_else(|| "settings the shell declined keep arriving".to_string())
}

/// Restarts the shell and waits up to `wait` for a new one to answer: a
/// shell whose identity ([`crate::perf::shell_identity`]) isn't the one
/// that answered before.
fn restart_and_wait(
    restart: impl FnOnce() -> Result<(), String>,
    identity: impl Fn() -> Option<String>,
    wait: Duration,
    poll: Duration,
) -> bool {
    let before = identity();
    if let Err(error) = restart() {
        tracing::warn!("restarting the shell failed: {error}");
        return false;
    }
    let deadline = Instant::now() + wait;
    while Instant::now() < deadline {
        std::thread::sleep(poll);
        if replaced(before.as_deref(), identity().as_deref()) {
            return true;
        }
    }
    false
}

/// A shell answers, and not the one that answered before the restart.
fn replaced(before: Option<&str>, now: Option<&str>) -> bool {
    now.is_some() && now != before
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::perf::shell_identity;
    use serde_json::json;
    use std::cell::RefCell;

    /// A setting the shell declined while Studio was saving is saved too
    /// before the restart; a failing save stops it.
    #[test]
    fn a_restart_waits_for_every_declined_setting_to_be_saved() {
        use mandara_services::runtime::block_on as block;
        let saves = std::cell::Cell::new(0);
        let waiting = std::cell::Cell::new(true);
        let save = || {
            saves.set(saves.get() + 1);
            waiting.set(false);
            std::future::ready(Ok(()))
        };
        // Declined during the first save: one more.
        let first = Some(std::future::ready(Ok(())));
        let settled = block(settle(first, || (!waiting.get()).then_some(7), save));
        assert_eq!((settled, saves.get()), (Ok(7), 1));
        // Nothing waits: no save.
        assert_eq!(block(settle(None::<std::future::Ready<_>>, || Some(3), || std::future::ready(Ok(())))), Ok(3));
        // A save that fails stops it, even when nothing waits after it.
        let waiting = std::cell::Cell::new(true);
        let failing = || {
            waiting.set(false);
            std::future::ready(Err("disk full".to_string()))
        };
        assert!(block(settle(None, || (!waiting.get()).then_some(1), failing)).is_err());
        let endless = || std::future::ready(Ok(()));
        assert!(block(settle(None, || None, endless)).is_err(), "declines that keep arriving");
    }

    const SOON: Duration = Duration::from_millis(1);
    const LONG: Duration = Duration::from_secs(5);
    const SHORT: Duration = Duration::from_millis(20);

    /// The identities of the `info` replies, one per call, then none.
    fn answers(replies: Vec<Option<serde_json::Value>>) -> impl Fn() -> Option<String> {
        let left = RefCell::new(replies.into_iter());
        move || left.borrow_mut().next().flatten().as_ref().and_then(shell_identity)
    }

    fn shell(pid: u32, instance: &str) -> Option<serde_json::Value> {
        Some(json!({ "pid": pid, "instance": instance, "version": "0.54.0" }))
    }

    /// Under the supervisor, a restart is a new process with a new pid.
    #[test]
    fn a_supervised_restart_is_seen() {
        let replies = vec![shell(10, "a"), shell(10, "a"), None, shell(11, "b")];
        assert!(restart_and_wait(|| Ok(()), answers(replies), LONG, SOON));
    }

    /// `mandara run` without the supervisor re-executes in place: the pid
    /// stays, the instance changes.
    #[test]
    fn a_restart_in_place_is_seen() {
        let replies = vec![shell(10, "a"), shell(10, "a"), None, shell(10, "b")];
        assert!(restart_and_wait(|| Ok(()), answers(replies), LONG, SOON));
    }

    /// A shell from before `instance` is told apart by its pid, and the
    /// shell it re-executes into has the field.
    #[test]
    fn a_shell_without_an_instance_is_told_apart_by_its_pid() {
        let old = |pid: u32| Some(json!({ "pid": pid, "version": "0.53.1" }));
        assert!(restart_and_wait(|| Ok(()), answers(vec![old(10), old(10), shell(10, "b")]), LONG, SOON));
        assert!(restart_and_wait(|| Ok(()), answers(vec![old(10), old(11)]), LONG, SOON));
        assert!(!restart_and_wait(|| Ok(()), answers(vec![old(10); 50]), SHORT, SOON));
    }

    /// The old shell still answering, or none answering, keeps the notice.
    #[test]
    fn only_a_new_shell_counts_as_restarted() {
        assert!(!restart_and_wait(|| Ok(()), answers(vec![shell(10, "a"); 50]), SHORT, SOON));
        assert!(!restart_and_wait(|| Ok(()), answers(vec![shell(10, "a"), None, None]), SHORT, SOON));
        // None answered before: any shell that answers now is new.
        assert!(replaced(None, Some("pid 10")));
    }

    /// Only a declined setting Studio hasn't saved yet holds a restart up;
    /// with nothing declined it restarts as it always did.
    #[test]
    fn only_an_unsaved_declined_setting_waits_for_studio_to_save() {
        assert_eq!(restart_plan(false, false), Restart::Direct);
        assert_eq!(restart_plan(false, true), Restart::Watched);
        assert_eq!(restart_plan(true, false), Restart::SavedFirst);
        assert_eq!(restart_plan(true, true), Restart::SavedFirst);
    }

    #[test]
    fn a_failed_restart_keeps_the_notice() {
        let replies = vec![shell(10, "a"), shell(11, "b")];
        assert!(!restart_and_wait(|| Err("no shell".into()), answers(replies), LONG, SOON));
    }
}
