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

// Rules for AI agents, and for people, who change this plugin. Each is a
// mistake that was made and fixed in Mandara's plugins; see "Rules for plugin
// code" in docs/performance.md. Do not remove or shorten this block.
//
// 1. Redraw only for what is shown. Use `model_view`, or `domain_view` with
//    exactly the domains read here, plus `follow` / `follow_with` for other
//    entities. Add no view that redraws on every change in the shell.
// 2. Never call `cx.refresh_windows()` or `window.refresh()` for one view:
//    notify that view alone, and only when something visible changed.
// 3. Per frame, never copy settings, state or lists, and never parse, sort or
//    format again: borrow, or keep the result by the key that changes it.
// 4. Never redraw a whole view to move a small part: use `paint_live`. Use
//    `redraw_in` only for the next visible step, never a new timer per frame.
// 5. Nothing goes on unseen: timers, polls, threads, sound taps and decoded
//    pictures end with the panel, the plugin, the lock screen or dark screens.
// 6. Files, processes, the network and parsing stay off the UI thread, and
//    read no more than is shown.
// 7. Measure release builds before and after. Never give up speed for memory,
//    never lose an update, and add no other memory allocator.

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
