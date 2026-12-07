//! Opens the CPUI greeter as a fullscreen `xdg_toplevel`, or runs the handoff
//! helper as `cpui-greeter greeter handoff -- <session…>`.

use cpui::run;
use cpui_greeter::{GreeterApp, app, handoff};

fn main() -> Result<(), cpui::Error> {
    let args: Vec<String> = std::env::args().collect();
    if let Some(command) = handoff::session_from_argv(&args) {
        if let Err(error) = handoff::run(&command) {
            eprintln!("handoff: {error}");
            std::process::exit(1);
        }
        return Ok(());
    }

    let greeter = if std::env::var_os("MANDARA_GREETER_LIVE").is_some() {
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
    run(app::options(), greeter)
}
