//! Date, time & location: a first-party plugin, on by default. It owns
//! Studio → Date, Time & Location's clock side: the system clock (time
//! zone and network time through systemd-timedated), the clock and date
//! formats, and the `time`, `time zone`, `time zones` and `time auto`
//! commands.
//!
//! The clock is essential, so switching the plugin off never changes
//! what it shows: the bar, lock screen and widgets keep the formats and
//! time zone already chosen, and still redraw at once when the system
//! clock changes. What stops is the extra: the system clock card (and its
//! time zone list) is released, the format rows wait behind the plugin's
//! offer, and the time commands are refused. The rows other features own
//! stay on the page: the 24-hour clock and week start (also in General),
//! your location, the weather and calendar events. The bar clock's "Show
//! seconds" (also on the Bar page) and "Date in the bar" are the clock
//! widget's and stay too. The Clock plugin's settings page lists the
//! formats as well; they leave it while this plugin is off. A system clock
//! change still waiting for polkit when it goes off is kept until it
//! finishes, so switching back on shows it waiting and gets its result.
//! Nothing saved is deleted.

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

use mandara_config::PluginsConfig;
use mandara_i18n::tk;
use mandara_plugins::{PluginInstance, PluginManifest, PluginRegistry};

pub const ID: &str = "date-time";

pub fn register(r: &mut PluginRegistry) {
    r.register(PluginManifest::builtin(ID, tk("Date, time & location"), tk("The system clock's time zone and network time, plus clock and date formats"), None), |_, _, _| PluginInstance::empty());
}

/// Whether the plugin is on in `plugins`, readable where the registry
/// isn't. It ships switched on, so only switching it off or removing it
/// turns it off.
pub fn on(plugins: &PluginsConfig) -> bool {
    !plugins.disabled.iter().any(|d| d == ID) && !plugins.is_removed(ID)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn on_until_switched_off_or_removed() {
        let mut plugins = PluginsConfig::default();
        assert!(on(&plugins));
        plugins.disabled.push(ID.into());
        assert!(!on(&plugins));
        plugins.disabled.clear();
        plugins.removed.push(ID.into());
        assert!(!on(&plugins));
    }

    #[test]
    fn it_owns_the_time_commands() {
        let mut r = PluginRegistry::default();
        super::super::register_builtin(&mut r);
        assert!(r.is_enabled(ID, &PluginsConfig::default()));
        for path in ["time", "time zone", "time zones", "time auto"] {
            let spec = r.commands.all().iter().find(|c| c.path == path).unwrap_or_else(|| panic!("{path} is registered"));
            assert_eq!(spec.owner, ID, "{path}");
        }
    }

    #[test]
    fn switching_it_off_keeps_the_clock_formats() {
        let mut cfg = mandara_config::ShellConfig::default();
        cfg.general.clock_24h = !cfg.general.clock_24h;
        cfg.datetime.leading_zero_12h = !cfg.datetime.leading_zero_12h;
        let before = cfg.clone();
        mandara_plugins::lifecycle::set_enabled(&mut cfg, ID, "Date, time & location", false, None).unwrap();
        assert!(!on(&cfg.plugins));
        assert_eq!(mandara_config::ShellConfig { plugins: before.plugins.clone(), ..cfg.clone() }, before);
        mandara_plugins::lifecycle::remove(&mut cfg, ID, "Date, time & location").unwrap();
        assert!(!on(&cfg.plugins));
        assert_eq!(mandara_config::ShellConfig { plugins: before.plugins.clone(), ..cfg }, before);
    }
}
