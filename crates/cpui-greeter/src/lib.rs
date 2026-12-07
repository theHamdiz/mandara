//! CPUI slice of Mandara Login.
//!
//! It runs as a fullscreen Wayland client under a kiosk compositor. Demo mode
//! is explicit; a greetd-launched process opts into live mode with
//! `MANDARA_GREETER_LIVE=1`.

pub mod app;
pub mod cli;
pub mod config;
pub mod greetd;
pub mod handoff;
pub mod i18n;
pub mod install;
pub mod looks;
pub mod power;
pub mod sessions;
pub mod theme;
pub mod transport;
pub mod users;
pub mod vt;

pub use app::{GreeterApp, User};

/// Runs the CPUI greeter or its short-lived VT/session handoff helper.
///
/// This lives in the library as well as the standalone binary so Mandara's
/// installed greeter launcher can enter the CPU UI without needing to ship a
/// second executable beside every update.
pub fn run() -> Result<(), cpui::Error> {
    let args: Vec<String> = std::env::args().collect();
    if let Some(command) = handoff::session_from_argv(&args) {
        if let Err(error) = handoff::run(&command) {
            eprintln!("handoff: {error}");
            std::process::exit(1);
        }
        return Ok(());
    }

    match cli::parse(&args) {
        cli::Command::Greeter => {}
        command => {
            let mut backend = cli::system_backend();
            match cli::execute(command, &mut backend) {
                Ok(text) => {
                    if !text.is_empty() {
                        println!("{text}");
                    }
                    return Ok(());
                }
                Err(error) => {
                    eprintln!("{error}");
                    std::process::exit(1);
                }
            }
        }
    }

    let greeter = if std::env::var_os("MANDARA_GREETER_LIVE").is_some() {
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
    let config = config::GreeterConfig::load(greeter.demo);
    cpui::run(app::options_with(&config), greeter)
}
