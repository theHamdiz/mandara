//! Lets go of a plugin page's state the moment its plugin is switched off
//! or removed, not when the page next renders (which may be never, if you
//! switch it off from Plugins or the terminal and don't come back).
//!
//! Studio calls [`StudioView::release_switched_off`] on every config
//! change. Each first-party plugin whose Studio page keeps state while it
//! is on has one entry in [`RELEASES`]; its release runs once per
//! switch-off. While the plugin stays off its page keeps nothing (it shows
//! the plugin's offer and starts no job), so nothing needs releasing again.
//!
//! A switch-off is seen two ways: the plugin was on at the last check and
//! is off now, or its switch-off count (`plugins.switch_offs`, kept by the
//! config store) moved. The count catches what the on/off bits can't: a
//! plugin switched off and straight back on from the terminal before
//! Studio read the config in between. A release must therefore also be
//! safe while the plugin is on again; the page then starts afresh.

use gpui::{App, Context};
use mandara_config::PluginsConfig;
use mandara_plugins::PluginRegistry;

use super::StudioView;

type Release = fn(&mut StudioView, &mut Context<StudioView>);

/// Each plugin whose page keeps state, and how to let go of it.
const RELEASES: [(&str, Release); 13] = [
    (mandara_ui::plugins::performance::ID, StudioView::release_performance),
    (mandara_ui::plugins::maintenance::ID, StudioView::release_maintenance),
    (mandara_ui::plugins::app_templates::ID, StudioView::release_app_templates),
    (mandara_ui::plugins::date_time::ID, StudioView::release_date_time),
    (mandara_ui::plugins::shortcuts::ID, StudioView::release_shortcuts),
    (mandara_ui::plugins::gpui_universe::ID, StudioView::universe_reset),
    (mandara_ui::plugins::compositor::ID, StudioView::release_compositor),
    (mandara_ui::plugins::typography::ID, StudioView::release_typography),
    (mandara_ui::plugins::displays::ID, StudioView::release_displays),
    (mandara_ui::plugins::input_devices::ID, StudioView::release_input),
    (mandara_ui::plugins::default_apps::ID, StudioView::release_default_apps),
    (mandara_ui::powerctl::hooks::ID, StudioView::release_automations),
    (mandara_ui::plugins::users::ID, StudioView::release_users),
];

const _: () = assert!(RELEASES.len() <= u32::BITS as usize, "one bit per entry");

/// Which [`RELEASES`] plugins were on at the last check (bit `i` for
/// entry `i`), and how often each had been switched off.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub(super) struct Seen {
    on: u32,
    offs: [u64; RELEASES.len()],
}

impl Seen {
    /// What is on now.
    pub(super) fn now(cx: &App) -> Self {
        Self::of(&mandara_ui::state::config(cx).read(cx).get().plugins, cx.try_global::<PluginRegistry>())
    }

    fn of(plugins: &PluginsConfig, registry: Option<&PluginRegistry>) -> Self {
        let mut seen = Self::default();
        for (i, (id, _)) in RELEASES.iter().enumerate() {
            if enabled(id, plugins, registry) {
                seen.on |= 1 << i;
            }
            seen.offs[i] = plugins.switch_offs(id);
        }
        seen
    }

    /// The entries switched off between `self` and `now`: on then and off
    /// now, or switched off (and maybe back on) in between. Only a count
    /// that grew means a switch-off: Factory reset and Restore keep the
    /// live counts, but a config written another way (by hand, or by an
    /// older Mandara) may lower them while the plugin stays on.
    fn switched_off(self, now: Self) -> u32 {
        let counted = self.offs.iter().zip(now.offs).enumerate().filter(|(_, (then, now))| *now > **then).fold(0, |bits, (i, _)| bits | 1 << i);
        (self.on & !now.on) | counted
    }
}

/// Whether default-on plugin `id` is on, by the registry when there is one.
fn enabled(id: &str, plugins: &PluginsConfig, registry: Option<&PluginRegistry>) -> bool {
    registry.map_or_else(|| !plugins.disabled.iter().any(|d| d == id) && !plugins.is_removed(id), |r| r.is_enabled(id, plugins))
}

impl StudioView {
    /// Releases the page state of every plugin switched off or removed
    /// since the last check.
    pub(super) fn release_switched_off(&mut self, cx: &mut Context<Self>) {
        let now = Seen::now(cx);
        let off = self.plugins_seen.switched_off(now);
        self.plugins_seen = now;
        for (i, (_, release)) in RELEASES.iter().enumerate() {
            if off & 1 << i != 0 {
                release(self, cx);
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn registry() -> PluginRegistry {
        let mut r = PluginRegistry::default();
        mandara_ui::plugins::register_builtin(&mut r);
        r
    }

    #[test]
    fn every_entry_is_a_default_on_first_party_plugin() {
        let r = registry();
        let plugins = PluginsConfig::default();
        for (id, _) in RELEASES {
            assert!(r.manifest(id).is_some(), "{id} is registered");
            assert!(r.is_enabled(id, &plugins), "{id} ships switched on");
        }
        assert_eq!(Seen::of(&plugins, Some(&r)), Seen::of(&plugins, None), "the fallback agrees with the registry");
    }

    #[test]
    fn a_release_runs_once_when_its_plugin_goes_off_or_is_removed() {
        let r = registry();
        let mut plugins = PluginsConfig::default();
        let on = Seen::of(&plugins, Some(&r));
        for (i, (id, _)) in RELEASES.iter().enumerate() {
            plugins.disabled.push((*id).into());
            let off = Seen::of(&plugins, Some(&r));
            assert_eq!(on.switched_off(off) & 1 << i, 1 << i, "{id} switched off");
            assert_eq!(off.switched_off(off), 0, "staying off releases nothing more");
            assert_eq!(off.switched_off(on), 0, "switching back on releases nothing");
            plugins.disabled.clear();
            plugins.removed.push((*id).into());
            assert_eq!(on.switched_off(Seen::of(&plugins, Some(&r))) & 1 << i, 1 << i, "{id} removed");
            plugins.removed.clear();
        }
        // Another plugin going off releases none of these pages.
        plugins.disabled.push("weather".into());
        assert_eq!(on.switched_off(Seen::of(&plugins, Some(&r))), 0);
    }

    /// `mandara msg plugins disable …` then `enable` from the terminal,
    /// both done before Studio reads the config: on at both reads, yet the
    /// page still lets go of what it kept from before the switch-off.
    #[test]
    fn an_off_and_on_studio_never_saw_still_releases_the_page() {
        let r = registry();
        let dir = tempfile::tempdir().unwrap();
        let mut shell = mandara_config::ConfigStore::open(dir.path().join("config.toml")).unwrap();
        let studio_read = Seen::of(&shell.get().plugins, Some(&r));
        for (i, (id, _)) in RELEASES.iter().enumerate() {
            let before = Seen::of(&shell.get().plugins, Some(&r));
            shell.update(|c| mandara_plugins::lifecycle::set_enabled(c, id, id, false, None).unwrap());
            shell.update(|c| mandara_plugins::lifecycle::set_enabled(c, id, id, true, None).unwrap());
            let after = Seen::of(&shell.get().plugins, Some(&r));
            assert_eq!(before.on & 1 << i, after.on & 1 << i, "{id} is on at both reads");
            assert_eq!(before.switched_off(after), 1 << i, "{id} alone is released");
            assert_eq!(after.switched_off(after), 0, "and only once");
        }
        let all = (1 << RELEASES.len()) - 1;
        assert_eq!(studio_read.switched_off(Seen::of(&shell.get().plugins, Some(&r))), all, "one read after all of them releases each");
    }

    /// Factory reset and Restore write a config whose counts are lower (or
    /// gone) while the plugins stay on: no switch-off, nothing released.
    #[test]
    fn a_reset_or_restored_config_lowering_the_counts_releases_nothing() {
        let r = registry();
        let dir = tempfile::tempdir().unwrap();
        let mut shell = mandara_config::ConfigStore::open(dir.path().join("config.toml")).unwrap();
        for (id, _) in RELEASES {
            shell.update(|c| mandara_plugins::lifecycle::set_enabled(c, id, id, false, None).unwrap());
            shell.update(|c| mandara_plugins::lifecycle::set_enabled(c, id, id, true, None).unwrap());
        }
        let counted = Seen::of(&shell.get().plugins, Some(&r));
        let reset = Seen::of(&mandara_config::ShellConfig::default().plugins, Some(&r));
        assert_eq!(counted.on, reset.on, "on in both");
        assert_eq!(counted.switched_off(reset), 0);
        // Counting goes on from there: the next switch-off is seen.
        let mut plugins = mandara_config::ShellConfig::default().plugins;
        plugins.switch_offs.insert(RELEASES[0].0.into(), 1);
        assert_eq!(reset.switched_off(Seen::of(&plugins, Some(&r))), 1);
    }
}
