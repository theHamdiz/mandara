//! Power actions for CPUI Mandara Login.
//!
//! Mirrors the GPUI greeter: `Suspend`/`Reboot`/`PowerOff` map to the login
//! manager's methods with `interactive = true`, run on a helper thread so the
//! UI keeps painting, and are refused outright in demo mode. Reboot and
//! power-off prepare the VT first.
//!
//! On Linux the manager is logind. On FreeBSD the manager is ConsoleKit2: a
//! timed-out call is retried once, a missing manager falls back to the base
//! system's fixed `shutdown`/`acpiconf` commands, and a refusal is never
//! retried another way. All D-Bus and command work is behind [`PowerBackend`],
//! so tests use recorders and never touch a system bus or run a command.

use std::sync::Arc;
use std::sync::mpsc::{self, Receiver};

use crate::i18n::tlf;

const LOGIND_DEST: &str = "org.freedesktop.login1";
const LOGIND_PATH: &str = "/org/freedesktop/login1";
const LOGIND_MANAGER: &str = "org.freedesktop.login1.Manager";
#[cfg(target_os = "freebsd")]
const CONSOLEKIT_DEST: &str = "org.freedesktop.ConsoleKit";
#[cfg(target_os = "freebsd")]
const CONSOLEKIT_PATH: &str = "/org/freedesktop/ConsoleKit/Manager";
#[cfg(target_os = "freebsd")]
const CONSOLEKIT_MANAGER: &str = "org.freedesktop.ConsoleKit.Manager";
const LOGIN_SCREEN_DOC: &str = "docs/login-manager.md#freebsd";
#[cfg(target_os = "freebsd")]
const MANAGER_TIMEOUT: std::time::Duration = std::time::Duration::from_secs(4);

#[derive(Copy, Clone, Debug, PartialEq, Eq)]
pub enum PowerAction {
    Suspend,
    Reboot,
    PowerOff,
}

impl PowerAction {
    pub const ALL: [Self; 3] = [Self::Suspend, Self::Reboot, Self::PowerOff];

    pub fn method(self) -> &'static str {
        match self {
            Self::Suspend => "Suspend",
            Self::Reboot => "Reboot",
            Self::PowerOff => "PowerOff",
        }
    }

    pub fn icon(self) -> &'static str {
        match self {
            Self::Suspend => "moon",
            Self::Reboot => "restart",
            Self::PowerOff => "power",
        }
    }

    pub fn label(self) -> String {
        match self {
            Self::Suspend => crate::i18n::tl("Sleep"),
            Self::Reboot => crate::i18n::tl("Restart"),
            Self::PowerOff => crate::i18n::tl("Shut Down"),
        }
    }

    pub fn prepares_vt(self) -> bool {
        matches!(self, Self::Reboot | Self::PowerOff)
    }
}

/// Why a backend could not do the action. The controller uses the kind, not
/// the text, to decide whether a retry or fallback is allowed.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum PowerError {
    /// No manager on the bus (missing service, socket or method).
    BusMissing,
    /// The manager was reached but did not answer in time.
    TimedOut,
    /// The manager answered "no" (polkit, another session, busy).
    Refused(String),
    Other(String),
}

impl std::fmt::Display for PowerError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::BusMissing => f.write_str("no power manager is available"),
            Self::TimedOut => f.write_str("the power manager did not answer"),
            Self::Refused(message) | Self::Other(message) => f.write_str(message),
        }
    }
}

/// Classifies zbus failures the same way the GPU implementation does.
fn from_zbus(error: zbus::Error) -> PowerError {
    match &error {
        zbus::Error::MethodError(name, description, _) => {
            let name = name.as_str();
            if matches!(name, "org.freedesktop.DBus.Error.ServiceUnknown" | "org.freedesktop.DBus.Error.NameHasNoOwner" | "org.freedesktop.DBus.Error.UnknownMethod") {
                PowerError::BusMissing
            } else {
                PowerError::Refused(description.clone().unwrap_or_else(|| name.to_string()))
            }
        }
        zbus::Error::InputOutput(io) if io.kind() == std::io::ErrorKind::TimedOut => PowerError::TimedOut,
        zbus::Error::InputOutput(_) | zbus::Error::Address(_) | zbus::Error::Connection(..) => PowerError::BusMissing,
        _ => PowerError::Other(error.to_string()),
    }
}

/// Injectable power backend. Tests never use the real implementations.
pub trait PowerBackend: Send + Sync + 'static {
    fn prepare_vt(&self);
    fn call(&self, action: PowerAction, interactive: bool) -> Result<(), PowerError>;
}

/// The login manager over D-Bus. `timeout` is set for ConsoleKit2, which can
/// be started by this very call and needs time for polkit to come up.
struct ManagerBackend {
    destination: &'static str,
    path: &'static str,
    interface: &'static str,
    #[cfg_attr(not(target_os = "freebsd"), allow(dead_code))]
    timeout: Option<std::time::Duration>,
}

impl PowerBackend for ManagerBackend {
    fn prepare_vt(&self) {
        crate::vt::prepare();
    }

    fn call(&self, action: PowerAction, interactive: bool) -> Result<(), PowerError> {
        zbus::block_on(async {
            #[cfg(not(target_os = "freebsd"))]
            let builder = zbus::connection::Builder::system().map_err(from_zbus)?;
            // ConsoleKit2 can be started by this very call; give polkit time.
            #[cfg(target_os = "freebsd")]
            let builder = zbus::connection::Builder::system()
                .map_err(from_zbus)?
                .method_timeout(self.timeout.unwrap_or(MANAGER_TIMEOUT));
            let connection = builder.build().await.map_err(from_zbus)?;
            let proxy = zbus::Proxy::new(&connection, self.destination, self.path, self.interface)
                .await
                .map_err(from_zbus)?;
            proxy.call::<_, _, ()>(action.method(), &(interactive,)).await.map_err(from_zbus)
        })
    }
}

/// FreeBSD base-system fallback. Every argv is fixed; nothing from the caller
/// reaches a command. Only the login screen's user is meant to run these.
#[cfg(target_os = "freebsd")]
struct DirectBackend;

/// The fixed argv for a login-manager method, or `None` where FreeBSD's
/// tools have no equivalent (`Hibernate` is deliberately unsupported).
pub fn direct_command(method: &str) -> Option<&'static [&'static str]> {
    match method {
        "PowerOff" => Some(&["/sbin/shutdown", "-p", "now"]),
        "Reboot" => Some(&["/sbin/shutdown", "-r", "now"]),
        "Suspend" => Some(&["/usr/sbin/acpiconf", "-s", "3"]),
        _ => None,
    }
}

#[cfg(target_os = "freebsd")]
impl PowerBackend for DirectBackend {
    fn prepare_vt(&self) {
        crate::vt::prepare();
    }

    fn call(&self, action: PowerAction, _interactive: bool) -> Result<(), PowerError> {
        let argv = direct_command(action.method())
            .ok_or_else(|| PowerError::Other(crate::i18n::tl("FreeBSD can't do this without ConsoleKit2")))?;
        let (program, args) = argv.split_first().ok_or_else(|| PowerError::Other("empty fallback command".into()))?;
        let status = std::process::Command::new(program)
            .args(args)
            .stdin(std::process::Stdio::null())
            .status()
            .map_err(|error| PowerError::Other(format!("{program}: {error}")))?;
        if status.success() {
            Ok(())
        } else {
            Err(PowerError::Other(format!("{argv:?} failed ({status})")))
        }
    }
}

fn logind_backend() -> ManagerBackend {
    ManagerBackend { destination: LOGIND_DEST, path: LOGIND_PATH, interface: LOGIND_MANAGER, timeout: None }
}

#[cfg(target_os = "freebsd")]
fn consolekit_backend() -> ManagerBackend {
    ManagerBackend { destination: CONSOLEKIT_DEST, path: CONSOLEKIT_PATH, interface: CONSOLEKIT_MANAGER, timeout: Some(MANAGER_TIMEOUT) }
}

/// Owns the manager, the optional fallback and the demo guard.
pub struct PowerController {
    primary: Arc<dyn PowerBackend>,
    fallback: Option<Arc<dyn PowerBackend>>,
    demo: bool,
    retry_timeouts: bool,
}

impl PowerController {
    /// Real platform selection: logind on Linux; ConsoleKit2 with a direct
    /// fallback and one timeout retry on FreeBSD.
    pub fn system(demo: bool) -> Self {
        #[cfg(target_os = "freebsd")]
        {
            Self::with_fallback(consolekit_backend(), DirectBackend, demo, true)
        }
        #[cfg(not(target_os = "freebsd"))]
        {
            Self::new(logind_backend(), demo)
        }
    }

    pub fn new<B: PowerBackend>(backend: B, demo: bool) -> Self {
        Self { primary: Arc::new(backend), fallback: None, demo, retry_timeouts: cfg!(target_os = "freebsd") }
    }

    pub fn with_fallback<P: PowerBackend, F: PowerBackend>(primary: P, fallback: F, demo: bool, retry_timeouts: bool) -> Self {
        Self { primary: Arc::new(primary), fallback: Some(Arc::new(fallback)), demo, retry_timeouts }
    }

    /// The FreeBSD decision table: one retry for an unanswered manager, the
    /// base tools only when no manager is there, never after a refusal.
    fn invoke(&self, action: PowerAction) -> Result<(), PowerError> {
        let mut result = self.primary.call(action, true);
        if self.retry_timeouts && matches!(result, Err(PowerError::TimedOut)) {
            result = self.primary.call(action, true);
        }
        match result {
            Err(PowerError::BusMissing) => match &self.fallback {
                Some(fallback) => fallback.call(action, true),
                None => Err(PowerError::BusMissing),
            },
            other => other,
        }
    }

    fn message(error: &PowerError) -> String {
        match error {
            PowerError::Refused(message) => tlf(
                "The login screen isn't allowed to do this ({error}). See {doc}",
                &[("error", message), ("doc", &LOGIN_SCREEN_DOC)],
            ),
            other => other.to_string(),
        }
    }

    pub fn start(&self, action: PowerAction) -> Result<Receiver<Result<(), String>>, String> {
        if self.demo {
            return Err(crate::i18n::tl("Power actions are disabled in the demo"));
        }
        let controller = self.clone();
        let (tx, rx) = mpsc::channel();
        std::thread::Builder::new()
            .name("cpui-greeter-power".into())
            .spawn(move || {
                if action.prepares_vt() {
                    controller.primary.prepare_vt();
                }
                let _ = tx.send(controller.invoke(action).map_err(|error| Self::message(&error)));
            })
            .map_err(|error| error.to_string())?;
        Ok(rx)
    }
}

impl Clone for PowerController {
    fn clone(&self) -> Self {
        Self {
            primary: self.primary.clone(),
            fallback: self.fallback.clone(),
            demo: self.demo,
            retry_timeouts: self.retry_timeouts,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::Mutex;

    #[derive(Clone, Default)]
    struct RecordingBackend {
        calls: Arc<Mutex<Vec<(PowerAction, bool)>>>,
        prepared: Arc<Mutex<u32>>,
        replies: Arc<Mutex<Vec<Result<(), PowerError>>>>,
    }

    impl RecordingBackend {
        fn with_replies(replies: Vec<Result<(), PowerError>>) -> Self {
            Self { replies: Arc::new(Mutex::new(replies)), ..Default::default() }
        }
    }

    impl PowerBackend for RecordingBackend {
        fn prepare_vt(&self) {
            *self.prepared.lock().expect("lock") += 1;
        }

        fn call(&self, action: PowerAction, interactive: bool) -> Result<(), PowerError> {
            self.calls.lock().expect("lock").push((action, interactive));
            let mut replies = self.replies.lock().expect("lock");
            if replies.is_empty() { Ok(()) } else { replies.remove(0) }
        }
    }

    fn outcome(controller: &PowerController, action: PowerAction) -> Result<(), String> {
        controller.start(action).expect("helper thread").recv().expect("reply")
    }

    fn call_count(backend: &RecordingBackend) -> usize {
        backend.calls.lock().expect("lock").len()
    }

    #[test]
    fn actions_map_to_manager_methods_and_icons() {
        assert_eq!(PowerAction::ALL.map(|action| action.method()), ["Suspend", "Reboot", "PowerOff"]);
        assert_eq!(PowerAction::ALL.map(|action| action.icon()), ["moon", "restart", "power"]);
        assert!(PowerAction::Reboot.prepares_vt());
        assert!(PowerAction::PowerOff.prepares_vt());
        assert!(!PowerAction::Suspend.prepares_vt());
        assert!(!PowerAction::ALL.iter().any(|action| action.label().is_empty()));
    }

    #[test]
    fn freebsd_base_commands_are_fixed() {
        assert_eq!(direct_command("PowerOff"), Some(&["/sbin/shutdown", "-p", "now"][..]));
        assert_eq!(direct_command("Reboot"), Some(&["/sbin/shutdown", "-r", "now"][..]));
        assert_eq!(direct_command("Suspend"), Some(&["/usr/sbin/acpiconf", "-s", "3"][..]));
        assert_eq!(direct_command("Hibernate"), None);
    }

    #[test]
    fn demo_refuses_every_action_without_touching_the_backend() {
        let backend = RecordingBackend::default();
        let controller = PowerController::new(backend.clone(), true);
        for action in PowerAction::ALL {
            assert!(controller.start(action).is_err());
        }
        assert_eq!(call_count(&backend), 0);
        assert_eq!(*backend.prepared.lock().expect("lock"), 0);
    }

    #[test]
    fn reboot_prepares_vt_and_calls_the_manager_interactively() {
        let backend = RecordingBackend::default();
        let controller = PowerController::new(backend.clone(), false);
        assert!(outcome(&controller, PowerAction::Reboot).is_ok());
        assert_eq!(*backend.calls.lock().expect("lock"), [(PowerAction::Reboot, true)]);
        assert_eq!(*backend.prepared.lock().expect("lock"), 1);
    }

    #[test]
    fn suspend_skips_vt_preparation() {
        let backend = RecordingBackend::default();
        let controller = PowerController::new(backend.clone(), false);
        assert!(outcome(&controller, PowerAction::Suspend).is_ok());
        assert_eq!(*backend.prepared.lock().expect("lock"), 0);
    }

    #[test]
    fn timed_out_manager_is_retried_once_when_enabled() {
        let primary = RecordingBackend::with_replies(vec![Err(PowerError::TimedOut), Ok(())]);
        let controller = PowerController::with_fallback(primary.clone(), RecordingBackend::default(), false, true);
        assert!(outcome(&controller, PowerAction::Reboot).is_ok());
        assert_eq!(call_count(&primary), 2);
    }

    #[test]
    fn timed_out_manager_is_not_retried_when_disabled() {
        let primary = RecordingBackend::with_replies(vec![Err(PowerError::TimedOut), Ok(())]);
        let controller = PowerController::with_fallback(primary.clone(), RecordingBackend::default(), false, false);
        assert_eq!(outcome(&controller, PowerAction::Reboot), Err("the power manager did not answer".into()));
        assert_eq!(call_count(&primary), 1);
    }

    #[test]
    fn missing_manager_selects_the_fallback() {
        let primary = RecordingBackend::with_replies(vec![Err(PowerError::BusMissing)]);
        let fallback = RecordingBackend::default();
        let controller = PowerController::with_fallback(primary.clone(), fallback.clone(), false, false);
        assert!(outcome(&controller, PowerAction::Suspend).is_ok());
        assert_eq!(call_count(&primary), 1);
        assert_eq!(*fallback.calls.lock().expect("lock"), [(PowerAction::Suspend, true)]);
    }

    #[test]
    fn refusal_is_never_fallen_back_or_retried() {
        let primary = RecordingBackend::with_replies(vec![Err(PowerError::Refused("Not Authorized".into())), Ok(())]);
        let fallback = RecordingBackend::default();
        let controller = PowerController::with_fallback(primary.clone(), fallback.clone(), false, true);
        let error = outcome(&controller, PowerAction::PowerOff).expect_err("refused");
        assert!(error.contains("Not Authorized"));
        assert!(error.contains(LOGIN_SCREEN_DOC));
        assert_eq!(call_count(&primary), 1);
        assert_eq!(call_count(&fallback), 0);
    }

    #[test]
    fn fallback_failure_propagates() {
        let primary = RecordingBackend::with_replies(vec![Err(PowerError::BusMissing)]);
        let fallback = RecordingBackend::with_replies(vec![Err(PowerError::Other("shutdown failed".into()))]);
        let controller = PowerController::with_fallback(primary, fallback, false, false);
        assert_eq!(outcome(&controller, PowerAction::PowerOff), Err("shutdown failed".into()));
    }
}
