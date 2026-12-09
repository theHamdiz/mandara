//! CPUI login screen for Mandara Login.
//!
//! It runs as a fullscreen Wayland client under a kiosk compositor. greetd's
//! socket makes it the real login screen; `MANDARA_GREETER_LIVE=1` opts a
//! standalone run in, and without either it runs the explicit demo.

pub mod app;
pub mod config;
pub mod greetd;
pub mod handoff;
pub mod i18n;
pub mod power;
pub mod sessions;
pub mod theme;
pub mod transport;
pub mod users;
pub mod vt;

pub use app::{GreeterApp, User};

#[derive(Debug, PartialEq)]
enum Invocation {
    Greeter,
    Handoff(Vec<String>),
}

fn invocation_from_argv(argv: &[String]) -> Result<Invocation, String> {
    if handoff::is_handoff_argv(argv) {
        return handoff::session_from_argv(argv)
            .map(Invocation::Handoff)
            .ok_or_else(|| "handoff needs a session command after --".into());
    }
    Ok(Invocation::Greeter)
}

/// Runs the CPUI greeter or its short-lived VT/session handoff helper.
///
/// This lives in the library as well as the standalone binary so Mandara's
/// installed greeter launcher can enter the CPU UI without needing to ship a
/// second executable beside every update.
pub fn run() -> Result<(), cpui::Error> {
    let args: Vec<String> = std::env::args().collect();
    match invocation_from_argv(&args) {
        Ok(Invocation::Handoff(command)) => {
            if let Err(error) = handoff::run(&command) {
                eprintln!("handoff: {error}");
                std::process::exit(1);
            }
            return Ok(());
        }
        Ok(Invocation::Greeter) => {}
        Err(error) => {
            eprintln!("handoff: {error}");
            std::process::exit(1);
        }
    }

    let live = transport::is_live();
    // The login screen's language comes from the greeter config, as in the
    // GPUI greeter. Set it before the app lists localized session names and
    // builds its labels; English shows until that language's pack exists.
    mandara_i18n::set_language(crate::config::GreeterConfig::load(!live).lang());
    let greeter = if live {
        match GreeterApp::live() {
            Ok(app) => app,
            Err(error) => {
                // A greeter started by greetd must never degrade into the
                // deliberately non-authenticating demo. Exiting makes greetd
                // restart the configured greeter instead of presenting a
                // screen that appears capable of login but is not.
                eprintln!("live greeter unavailable: {error}");
                std::process::exit(1);
            }
        }
    } else {
        GreeterApp::default()
    };
    cpui::run(app::options(), greeter)
}

#[cfg(test)]
mod tests {
    #[test]
    fn malformed_handoff_never_falls_through_to_the_greeter() {
        let argv = ["cpui-greeter", "greeter", "handoff", "--"]
            .into_iter()
            .map(str::to_string)
            .collect::<Vec<_>>();

        assert_eq!(super::invocation_from_argv(&argv), Err("handoff needs a session command after --".into()));
    }
}
