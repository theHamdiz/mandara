//! Input devices: a first-party plugin, on by default. It owns Studio →
//! Input (keyboard layouts and repeat, mouse, touchpad, focus follows the
//! pointer) and the `input layouts` command. The cursor's theme and size
//! are the Cursor themes plugin's.
//!
//! Your keyboard and pointer are essential, so switching the plugin off
//! never changes how they behave: every layout, speed and gesture already
//! chosen stays in the compositor drop-in, the layout switch keeps its
//! shortcut and the bar keeps its labels. What goes is the page: it offers
//! the plugin and Studio lets go of the keyboard-layout catalog and the
//! fields it had built. Nothing saved is deleted.

use mandara_i18n::tk;
use mandara_plugins::{PluginInstance, PluginManifest, PluginRegistry};

pub const ID: &str = "input-devices";

pub fn register(r: &mut PluginRegistry) {
    r.register(PluginManifest::builtin(ID, tk("Input devices"), tk("Set up your keyboard layouts, mouse and touchpad"), None), |_, _, _| PluginInstance::empty());
}

#[cfg(test)]
mod tests {
    use super::*;
    use mandara_config::ShellConfig;

    #[test]
    fn it_is_on_until_switched_off_or_removed_and_owns_the_layout_search() {
        let mut r = PluginRegistry::default();
        super::super::register_builtin(&mut r);
        let cfg = ShellConfig::default();
        assert!(r.is_enabled(ID, &cfg.plugins));
        let owned: Vec<&str> = r.commands.all().iter().filter(|c| c.owner == ID).map(|c| c.path).collect();
        assert_eq!(owned, ["input layouts"], "switching layouts and the cursor stay with their own owners");
    }

    #[test]
    fn switching_it_off_keeps_every_input_setting() {
        let mut r = PluginRegistry::default();
        super::super::register_builtin(&mut r);
        let mut cfg = ShellConfig::default();
        let input = &mut cfg.compositor.input;
        input.keyboard.layouts.push(mandara_config::input::KeyboardLayout { layout: "ara".into(), variant: String::new() });
        input.keyboard.labels.insert("ara".into(), "ع".into());
        input.keyboard.switch_shortcut = Some("grp:alt_shift_toggle".into());
        let saved = cfg.compositor.clone();
        mandara_plugins::lifecycle::set_enabled(&mut cfg, ID, "Input devices", false, None).unwrap();
        assert!(!r.is_enabled(ID, &cfg.plugins));
        assert!(cfg.compositor == saved, "the drop-in is written from the same settings");
        mandara_plugins::lifecycle::remove(&mut cfg, ID, "Input devices").unwrap();
        assert!(!r.is_enabled(ID, &cfg.plugins));
        assert!(cfg.compositor == saved);
    }
}
