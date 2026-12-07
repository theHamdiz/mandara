//! Standalone entrypoint for CPUI Mandara Login.

#[derive(Copy, Clone, Debug, PartialEq, Eq)]
enum Action {
    Run,
    Version,
    Help,
}

fn parse_action<I, S>(args: I) -> Result<Action, String>
where
    I: IntoIterator<Item = S>,
    S: AsRef<str>,
{
    let mut args = args.into_iter();
    let Some(first) = args.next() else { return Ok(Action::Run) };
    if let Some(extra) = args.next() {
        return Err(format!("unexpected argument: {}", extra.as_ref()));
    }
    match first.as_ref() {
        "--version" | "-V" => Ok(Action::Version),
        "--help" | "-h" => Ok(Action::Help),
        value => Err(format!("unknown option: {value}")),
    }
}

const HELP: &str = "Usage: cpui-greeter [--help] [--version]\n\nRun Mandara Login's standalone CPUI greeter.";

fn main() -> Result<(), cpui::Error> {
    match parse_action(std::env::args().skip(1)) {
        Ok(Action::Run) => cpui_greeter::run(),
        Ok(Action::Version) => {
            println!("cpui-greeter {}", mandara_version::version());
            Ok(())
        }
        Ok(Action::Help) => {
            println!("{HELP}");
            Ok(())
        }
        Err(error) => {
            eprintln!("{error}\n\n{HELP}");
            std::process::exit(2);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn standalone_cli_keeps_metadata_requests_out_of_the_ui() {
        assert_eq!(parse_action(std::iter::empty::<&str>()), Ok(Action::Run));
        assert_eq!(parse_action(["--version"]), Ok(Action::Version));
        assert_eq!(parse_action(["--help"]), Ok(Action::Help));
        assert!(parse_action(["--unexpected"]).is_err());
    }
}
