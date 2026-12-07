//! Opens the CPUI greeter as a fullscreen `xdg_toplevel`.

use cpui::run;
use cpui_greeter::{GreeterApp, app};

fn main() -> Result<(), cpui::Error> {
    let demo = if std::env::var_os("MANDARA_GREETER_LIVE").is_some() {
        match GreeterApp::live() {
            Ok(app) => app,
            Err(error) => {
                eprintln!("live greeter unavailable: {error}; falling back to demo");
                GreeterApp::default()
            }
        }
    } else {
        GreeterApp::default()
    };
    run(app::options(), demo)
}
