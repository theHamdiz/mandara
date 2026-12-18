//! A notification with one action, posted like any app posts one
//! (`org.freedesktop.Notifications.Notify` on the session bus), so it works
//! with Mandara's own notification daemon and with any other.
//!
//! The returned channel answers `true` when the action (or the notification
//! itself) was clicked, `false` when it was closed another way or couldn't
//! be posted.

use std::collections::HashMap;

use futures::StreamExt as _;

const NOTIFICATIONS: &str = "org.freedesktop.Notifications";
const NOTIFICATIONS_PATH: &str = "/org/freedesktop/Notifications";
/// The action a click on the notification itself invokes.
const DEFAULT_ACTION: &str = "default";
/// `expire_timeout` of -1: the server's own default.
const SERVER_DEFAULT_TIMEOUT: i32 = -1;

/// Posts a notification with one action labelled `action`.
pub fn post_with_action(app: &str, icon: &str, summary: &str, body: &str, action: &str) -> async_channel::Receiver<bool> {
    post_with_action_confirmed(app, icon, summary, body, action).clicked
}

/// The answers to a notification posted with [`post_with_action_confirmed`].
pub struct Posted {
    /// `true` once the notification server accepted it; closed without an
    /// answer when it couldn't be posted.
    pub accepted: async_channel::Receiver<bool>,
    /// As [`post_with_action`]'s channel.
    pub clicked: async_channel::Receiver<bool>,
}

/// [`post_with_action`], also telling whether the notification was posted.
pub fn post_with_action_confirmed(app: &str, icon: &str, summary: &str, body: &str, action: &str) -> Posted {
    let (accepted_tx, accepted) = async_channel::bounded(1);
    let (tx, clicked) = async_channel::bounded(1);
    let (app, icon, summary, body, action) = (app.to_string(), icon.to_string(), summary.to_string(), body.to_string(), action.to_string());
    crate::runtime::spawn("desktop-notify", async move {
        let result = with_action(&app, &icon, &summary, &body, &action, &accepted_tx).await;
        drop(accepted_tx);
        let clicked = result.unwrap_or_else(|e| {
            tracing::debug!("notification: {e}");
            false
        });
        let _ = tx.send(clicked).await;
    });
    Posted { accepted, clicked }
}

/// How a notification with an action ended.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Answer {
    /// Its action was clicked.
    Clicked,
    /// It was shown, then closed or dismissed.
    Dismissed,
    /// It never reached a notification server (no session bus, no server,
    /// `Notify` failed): nobody saw it.
    NotShown,
}

impl Answer {
    /// [`with_action`] fails only before the server took the notification.
    fn of(result: zbus::Result<bool>) -> Answer {
        match result {
            Ok(true) => Answer::Clicked,
            Ok(false) => Answer::Dismissed,
            Err(e) => {
                tracing::debug!("notification: {e}");
                Answer::NotShown
            }
        }
    }
}

/// [`post_with_action`] that tells a notification nobody saw apart from
/// one that was dismissed.
pub fn ask(app: &str, icon: &str, summary: &str, body: &str, action: &str) -> async_channel::Receiver<Answer> {
    let (tx, rx) = async_channel::bounded(1);
    let (app, icon, summary, body, action) = (app.to_string(), icon.to_string(), summary.to_string(), body.to_string(), action.to_string());
    crate::runtime::spawn("desktop-notify", async move {
        // `ask` reports a notification nobody saw through its answer.
        let (accepted, _) = async_channel::bounded(1);
        let _ = tx.send(Answer::of(with_action(&app, &icon, &summary, &body, &action, &accepted).await)).await;
    });
    rx
}

/// Posts a plain notification (no action); a failure to post is only
/// logged. Used where a message must not be lost though its page is gone.
pub fn post(app: &str, icon: &str, summary: &str, body: &str) {
    let (app, icon, summary, body) = (app.to_string(), icon.to_string(), summary.to_string(), body.to_string());
    crate::runtime::spawn("desktop-notify", async move {
        if let Err(e) = notify(&app, &icon, &summary, &body).await {
            tracing::warn!("notification: {e}: {summary}: {body}");
        }
    });
}

async fn notify(app: &str, icon: &str, summary: &str, body: &str) -> zbus::Result<u32> {
    let conn = crate::runtime::session().await?;
    let proxy = crate::actor::proxy(&conn, NOTIFICATIONS, NOTIFICATIONS_PATH, NOTIFICATIONS).await?;
    let hints: HashMap<&str, zbus::zvariant::Value> = HashMap::new();
    proxy.call("Notify", &(app, 0u32, icon, summary, body, Vec::<&str>::new(), hints, SERVER_DEFAULT_TIMEOUT)).await
}

/// `Err`: it was never shown (every failure comes before `Notify`
/// returns). `Ok(clicked)` once it was.
/// `accepted` hears `true` once the server took it.
async fn with_action(app: &str, icon: &str, summary: &str, body: &str, action: &str, accepted: &async_channel::Sender<bool>) -> zbus::Result<bool> {
    let conn = crate::runtime::session().await?;
    let proxy = crate::actor::proxy(&conn, NOTIFICATIONS, NOTIFICATIONS_PATH, NOTIFICATIONS).await?;
    // Subscribed before posting, so a quick click is never missed.
    let mut invoked = proxy.receive_signal("ActionInvoked").await?;
    let mut closed = proxy.receive_signal("NotificationClosed").await?;
    let actions = vec![DEFAULT_ACTION, action];
    let hints: HashMap<&str, zbus::zvariant::Value> = HashMap::new();
    let id: u32 = proxy.call("Notify", &(app, 0u32, icon, summary, body, actions, hints, SERVER_DEFAULT_TIMEOUT)).await?;
    let _ = accepted.try_send(true);
    loop {
        use futures::future::Either;
        match futures::future::select(invoked.next(), closed.next()).await {
            Either::Left((Some(msg), _)) => {
                if msg.body().deserialize::<(u32, String)>().is_ok_and(|(nid, _)| nid == id) {
                    return Ok(true);
                }
            }
            Either::Right((Some(msg), _)) => {
                if msg.body().deserialize::<(u32, u32)>().is_ok_and(|(nid, _)| nid == id) {
                    return Ok(false);
                }
            }
            Either::Left((None, _)) | Either::Right((None, _)) => return Ok(false),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Only a notification that never reached a server counts as unseen; a
    /// shown one that was closed is an answer.
    #[test]
    fn a_failed_notify_is_told_apart_from_a_dismissal() {
        assert_eq!(Answer::of(Ok(true)), Answer::Clicked);
        assert_eq!(Answer::of(Ok(false)), Answer::Dismissed);
        assert_eq!(Answer::of(Err(zbus::Error::Failure("no notification server".into()))), Answer::NotShown);
    }
}
