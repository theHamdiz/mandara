//! Studio's bounded broker transport to the shell's existing IPC server.

use std::path::PathBuf;
use std::sync::Arc;

use mandara_plugins::live_wallpaper::Request;
use mandara_ui::plugins::external::{SettingsRelay, SettingsRelayError};
use serde_json::Value;

fn arguments(request: &Request) -> Result<Vec<String>, String> {
    let json = serde_json::to_string(request).map_err(|e| e.to_string())?;
    Request::parse(&json)?;
    Ok(vec!["plugins".into(), "live".into(), json])
}

pub fn connect(socket: PathBuf, cx: &mut gpui::App) {
    let live = socket.clone();
    cx.set_global(mandara_ui::plugins::external::ShellRelay(Arc::new(move |request| {
        match crate::ipc::send(&live, &arguments(request)?) {
            Ok(reply) if reply.ok => Ok(reply.data.unwrap_or(Value::Null)),
            Ok(reply) => Err(reply.error.unwrap_or_default()),
            Err(error) => Err(format!("{error:#}")),
        }
    })));
    // Plugins' settings are committed by the shell, which checks their
    // grants there; Studio commits them itself only with no shell running.
    cx.set_global(SettingsRelay(Arc::new(move |requests| {
        let json = serde_json::to_string(requests).map_err(|e| SettingsRelayError::Failed(e.to_string()))?;
        outcome(crate::ipc::send(&socket, &settings_arguments(json)))
    })));
}

/// What the shell's reply to `plugins settings` means for the requests.
fn outcome(reply: anyhow::Result<crate::ipc::WireResponse>) -> Result<Value, SettingsRelayError> {
    match reply {
        Ok(reply) if reply.ok => Ok(reply.data.unwrap_or(Value::Null)),
        // The IPC thread stopped waiting: the shell drops the requests if
        // it hasn't started them, but it may have just finished them.
        Ok(reply) if reply.error.as_deref() == Some(crate::ipc::NO_ANSWER_IN_TIME) => Err(SettingsRelayError::Unknown(crate::ipc::NO_ANSWER_IN_TIME.into())),
        // The shell refused them before applying any (a malformed list).
        Ok(reply) => Err(SettingsRelayError::Failed(reply.error.unwrap_or_default())),
        Err(error) if offline(&error) => Err(SettingsRelayError::Offline(format!("{error:#}"))),
        // Sent, maybe taken, but no answer read (a timeout, a reset).
        Err(error) => Err(SettingsRelayError::Unknown(format!("{error:#}"))),
    }
}

fn settings_arguments(json: String) -> Vec<String> {
    vec!["plugins".into(), "settings".into(), json]
}

/// Whether nothing listens on the shell's socket (so nothing was sent).
fn offline(error: &anyhow::Error) -> bool {
    error.downcast_ref::<std::io::Error>().is_some_and(|e| matches!(e.kind(), std::io::ErrorKind::NotFound | std::io::ErrorKind::ConnectionRefused))
}

#[cfg(test)]
mod tests {
    use super::*;
    use mandara_plugins::live_wallpaper::Action;

    #[test]
    fn paths_stay_inside_one_json_argument_to_a_fixed_command() {
        let request = Request { generation: 7, plugin: "workshop".into(), action: Action::Render { root: "/approved folder".into(), project: "/approved folder/\"project\"\n123".into(), output: Some("DP-1".into()) } };
        let arguments = arguments(&request).unwrap();
        assert_eq!(&arguments[..2], ["plugins", "live"]);
        assert_eq!(arguments.len(), 3);
        assert_eq!(Request::parse(&arguments[2]).unwrap(), request);
    }

    /// Studio's settings requests reach the shell as one JSON argument to a
    /// fixed command, which the shell parses and checks again.
    #[test]
    fn settings_requests_cross_as_one_checked_argument() {
        use mandara_plugins::settings_scope::{Remote, Request as Settings};
        let requests = [Remote { plugin: "moon".into(), generation: 4, scope: "/style".into(), request: Settings::Set(vec![("/style/shadows".into(), serde_json::json!(false))]) }];
        let arguments = settings_arguments(serde_json::to_string(&requests).unwrap());
        assert_eq!(&arguments[..2], ["plugins", "settings"]);
        assert_eq!(Remote::parse_list(&arguments[2]).unwrap(), requests);
        // As `ipc::send` reports a failed connect: the io error under context.
        let connect = |kind| anyhow::Error::from(std::io::Error::from(kind)).context("is Mandara running? could not connect");
        assert!(offline(&connect(std::io::ErrorKind::ConnectionRefused)) && offline(&connect(std::io::ErrorKind::NotFound)));
        assert!(!offline(&anyhow::Error::from(std::io::Error::from(std::io::ErrorKind::TimedOut))), "a shell that timed out may have applied them");
    }

    /// A plugin can tell a refusal from a request whose outcome isn't
    /// known: no answer read, or the shell's own "didn't answer in time",
    /// is never a plain failure; nothing listening is the offline case.
    #[test]
    fn a_late_or_lost_answer_is_an_unknown_outcome() {
        use crate::ipc::{NO_ANSWER_IN_TIME, WireResponse};
        let io = |kind| Err(anyhow::Error::from(std::io::Error::from(kind)));
        assert!(matches!(outcome(io(std::io::ErrorKind::WouldBlock)), Err(SettingsRelayError::Unknown(_))));
        assert!(matches!(outcome(io(std::io::ErrorKind::ConnectionReset)), Err(SettingsRelayError::Unknown(_))));
        assert!(matches!(outcome(Ok(WireResponse::err(NO_ANSWER_IN_TIME))), Err(SettingsRelayError::Unknown(_))));
        assert!(matches!(outcome(Ok(WireResponse::err("invalid settings requests"))), Err(SettingsRelayError::Failed(_))));
        assert!(matches!(outcome(io(std::io::ErrorKind::ConnectionRefused)), Err(SettingsRelayError::Offline(_))));
        assert_eq!(outcome(Ok(WireResponse::ok(serde_json::json!([])))).unwrap(), serde_json::json!([]));
    }

    /// The shell drops a plugin settings request whose client stopped
    /// waiting (it was told the shell didn't answer in time) before it
    /// starts it; anything else, and one still awaited, runs.
    #[test]
    fn plugin_settings_nobody_waits_for_never_run_late() {
        use crate::ipc::skip_when_abandoned;
        let words = |line: &str| line.split(' ').map(String::from).collect::<Vec<_>>();
        let (reply, waiting) = async_channel::bounded(1);
        assert!(!skip_when_abandoned(&words("plugins settings []"), &reply));
        drop(waiting);
        assert!(skip_when_abandoned(&words("plugins settings []"), &reply));
        assert!(!skip_when_abandoned(&words("panel open media"), &reply));
    }
}
