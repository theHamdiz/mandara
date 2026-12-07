//! Opens the CPUI greeter as a fullscreen `xdg_toplevel`, or runs the handoff
//! helper as `cpui-greeter greeter handoff -- <session…>`.

use cpui::run;
use cpui_greeter::{GreeterApp, app, handoff};

fn main() -> Result<(), cpui::Error> {
    let args: Vec<String> = std::env::args().collect();
    if args.get(1).is_some_and(|arg| arg == "handoff") {
        let command = args.iter().skip(2).filter(|arg| arg.as_str() != "--").cloned().collect::<Vec<_>>();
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
