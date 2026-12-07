//! Opens the CPUI greeter as a fullscreen `xdg_toplevel`, runs the handoff
//! helper (`greeter handoff -- <session…>`), or executes `greeter install` /
//! `greeter power-rule` plans against the injected system backend.

use cpui::run;
use cpui_greeter::{GreeterApp, app, cli, config::GreeterConfig, handoff};

fn main() -> Result<(), cpui::Error> {
    let args: Vec<String> = std::env::args().collect();
    if let Some(command) = handoff_command(&args) {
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

/// Parses the handoff invocation emitted by [`handoff::wrap_command`].
///
/// The delimiter belongs to this command only. A later `--` is an argument
/// for the session and must reach it unchanged.
fn handoff_command(args: &[String]) -> Option<Vec<String>> {
    if args.get(1).is_none_or(|arg| arg != "greeter") || args.get(2).is_none_or(|arg| arg != "handoff") {
        return None;
    }
    let command = args.get(3..)?;
    Some(command.strip_prefix(&["--".into()]).unwrap_or(command).to_vec())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn handoff_parser_accepts_the_exact_wrapper_output_and_preserves_later_delimiters() {
        let wrapped = handoff::wrap_command_with_exe(
            "/usr/bin/cpui-greeter",
            &["niri-session".into(), "--".into(), "--config".into(), "/tmp/niri.kdl".into()],
        );
        assert_eq!(
            handoff_command(&wrapped),
            Some(vec!["niri-session".into(), "--".into(), "--config".into(), "/tmp/niri.kdl".into()])
        );
    }
}
