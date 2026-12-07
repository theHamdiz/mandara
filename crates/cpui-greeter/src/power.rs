//! Power actions for CPUI Mandara Login.
//!
//! Mirrors the GPUI greeter: `Suspend`/`Reboot`/`PowerOff` map to logind's
//! `org.freedesktop.login1.Manager` methods with `interactive = true`, run on a
//! helper thread so the UI keeps painting, and are refused outright in demo
//! mode. Reboot and power-off prepare the VT first.
//!
//! The real call is behind [`PowerBackend`], so tests inject a recorder and
//! never contact a system bus or run a shutdown command.

use std::sync::mpsc::{self, Receiver};

use crate::i18n::tl;

const LOGIND_DEST: &str = "org.freedesktop.login1";
const LOGIND_PATH: &str = "/org/freedesktop/login1";
const LOGIND_MANAGER: &str = "org.freedesktop.login1.Manager";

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
            Self::Suspend => tl("Sleep"),
            Self::Reboot => tl("Restart"),
            Self::PowerOff => tl("Shut Down"),
        }
    }

    /// Reboot and power-off blank the login VT before logind tears the session
    /// down; suspend leaves it alone.
    pub fn prepares_vt(self) -> bool {
        matches!(self, Self::Reboot | Self::PowerOff)
    }
}

/// Injectable power backend. `call` must never be used by demo-mode tests.
pub trait PowerBackend: Clone + Send + 'static {
    fn prepare_vt(&self);
    fn call(&self, action: PowerAction, interactive: bool) -> Result<(), String>;
}

/// Owns the backend and the demo guard. Clones the backend into the helper
/// thread so the UI is not blocked while logind or polkit think.
pub struct PowerController<B: PowerBackend> {
    backend: B,
    demo: bool,
}

impl<B: PowerBackend> PowerController<B> {
    pub fn new(backend: B, demo: bool) -> Self {
        Self { backend, demo }
    }

    pub fn start(&self, action: PowerAction) -> Result<Receiver<Result<(), String>>, String> {
        if self.demo {
            return Err(tl("Power actions are disabled in the demo"));
        }
        let backend = self.backend.clone();
        let (tx, rx) = mpsc::channel();
        std::thread::Builder::new()
            .name("cpui-greeter-power".into())
            .spawn(move || {
                if action.prepares_vt() {
                    backend.prepare_vt();
                }
                let _ = tx.send(backend.call(action, true));
            })
            .map_err(|error| error.to_string())?;
        Ok(rx)
    }
}

/// Real logind backend. Only constructed in live mode by the shell; tests use
/// a recording backend instead. FreeBSD's ConsoleKit2 fallbacks are not
/// implemented here.
#[derive(Clone, Default)]
pub struct LogindBackend;

impl PowerBackend for LogindBackend {
    fn prepare_vt(&self) {
        crate::vt::prepare();
    }

    fn call(&self, action: PowerAction, interactive: bool) -> Result<(), String> {
        zbus::block_on(async {
            let connection = zbus::Connection::system().await.map_err(|error| error.to_string())?;
            let proxy = zbus::Proxy::new(&connection, LOGIND_DEST, LOGIND_PATH, LOGIND_MANAGER)
                .await
                .map_err(|error| error.to_string())?;
            proxy.call::<_, _, ()>(action.method(), &(interactive,)).await.map_err(|error| error.to_string())
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::{Arc, Mutex};

    #[derive(Clone, Default)]
    struct RecordingBackend {
        calls: Arc<Mutex<Vec<(PowerAction, bool)>>>,
        prepared: Arc<Mutex<u32>>,
        failure: Arc<Mutex<Option<String>>>,
    }

    impl PowerBackend for RecordingBackend {
        fn prepare_vt(&self) {
            *self.prepared.lock().expect("lock") += 1;
        }

        fn call(&self, action: PowerAction, interactive: bool) -> Result<(), String> {
            self.calls.lock().expect("lock").push((action, interactive));
            match self.failure.lock().expect("lock").clone() {
                Some(error) => Err(error),
                None => Ok(()),
            }
        }
    }

    #[test]
    fn actions_map_to_logind_methods_and_icons() {
        assert_eq!(PowerAction::ALL.map(|action| action.method()), ["Suspend", "Reboot", "PowerOff"]);
        assert_eq!(PowerAction::ALL.map(|action| action.icon()), ["moon", "restart", "power"]);
        assert!(PowerAction::Reboot.prepares_vt());
        assert!(PowerAction::PowerOff.prepares_vt());
        assert!(!PowerAction::Suspend.prepares_vt());
        assert!(!PowerAction::ALL.iter().any(|action| action.label().is_empty()));
    }

    #[test]
    fn demo_refuses_every_action_without_touching_the_backend() {
        let backend = RecordingBackend::default();
        let controller = PowerController::new(backend.clone(), true);
        for action in PowerAction::ALL {
            assert!(controller.start(action).is_err());
        }
        assert!(backend.calls.lock().expect("lock").is_empty());
        assert_eq!(*backend.prepared.lock().expect("lock"), 0);
    }

    #[test]
    fn reboot_prepares_vt_and_calls_logind_interactively() {
        let backend = RecordingBackend::default();
        let controller = PowerController::new(backend.clone(), false);
        let outcome = controller.start(PowerAction::Reboot).expect("helper thread").recv().expect("reply");
        assert!(outcome.is_ok());
        assert_eq!(*backend.calls.lock().expect("lock"), [(PowerAction::Reboot, true)]);
        assert_eq!(*backend.prepared.lock().expect("lock"), 1);
    }

    #[test]
    fn suspend_skips_vt_preparation() {
        let backend = RecordingBackend::default();
        let controller = PowerController::new(backend.clone(), false);
        controller.start(PowerAction::Suspend).expect("helper thread").recv().expect("reply").expect("ok");
        assert_eq!(*backend.prepared.lock().expect("lock"), 0);
    }

    #[test]
    fn backend_failure_reaches_the_receiver() {
        let backend = RecordingBackend::default();
        *backend.failure.lock().expect("lock") = Some("Access denied".into());
        let controller = PowerController::new(backend.clone(), false);
        let outcome = controller.start(PowerAction::PowerOff).expect("helper thread").recv().expect("reply");
        assert_eq!(outcome, Err("Access denied".into()));
    }
}
