//! Opens the CPUI greeter as a fullscreen `xdg_toplevel`.

use cpui::run;
use cpui_greeter::GreeterApp;

fn main() -> Result<(), cpui::Error> {
    run(cpui_greeter::app::options(), GreeterApp::default())
}
