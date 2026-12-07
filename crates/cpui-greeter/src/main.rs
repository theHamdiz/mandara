//! Opens the CPUI greeter as a fullscreen `xdg_toplevel`, runs the handoff
//! helper (`greeter handoff -- <session…>`), or executes `greeter install` /
//! `greeter power-rule` plans against the injected system backend.

use cpui::run;
use cpui_greeter::{GreeterApp, app, cli, config::GreeterConfig, handoff};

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
                eprintln!("live greeter unavailable: {error}; falling back to demo");
                GreeterApp::default()
            }
        }
    } else {
        GreeterApp::default()
    };
    let config = GreeterConfig::load(greeter.demo);
    run(app::options_with(&config), greeter)
}
