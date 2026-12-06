//! Opens the CPUI Studio window as a normal `xdg_toplevel`.

use cpui::{Options, run};
use mandara_studio_cpui::{StudioApp, config_model::ConfigModel, theme_bridge};

fn main() -> Result<(), cpui::Error> {
    let (light, dark) = theme_bridge::themes_with(ConfigModel::default().snapshot());
    let options = Options::new("Mandara Studio").size(960, 640).themes(light, dark);
    run(options, StudioApp::default())
}
