//! Lets go of a plugin page's state the moment its plugin is switched off
//! or removed, not when the page next renders (which may be never, if you
//! switch it off from Plugins or the terminal and don't come back).
//!
//! Studio calls [`StudioView::release_switched_off`] on every config
//! change. Each first-party plugin whose Studio page keeps state while it
//! is on has one entry in [`RELEASES`]; its release runs once per on → off
//! change. While the plugin stays off its page keeps nothing (it shows the
//! plugin's offer and starts no job), so nothing needs releasing again.

use gpui::{App, Context};
use mandara_config::PluginsConfig;
use mandara_plugins::PluginRegistry;

use super::StudioView;

type Release = fn(&mut StudioView, &mut Context<StudioView>);

/// Each plugin whose page keeps state, and how to let go of it.
const RELEASES: [(&str, Release); 2] = [
    (mandara_ui::plugins::performance::ID, StudioView::release_performance),
    (mandara_ui::plugins::maintenance::ID, StudioView::release_maintenance),
];

const _: () = assert!(RELEASES.len() <= u32::BITS as usize, "one bit per entry");

/// Which [`RELEASES`] plugins were on at the last check (bit `i` for
/// entry `i`).
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub(super) struct Seen(u32);

impl Seen {
    /// What is on now.
    pub(super) fn now(cx: &App) -> Self {
        Self::of(&mandara_ui::state::config(cx).read(cx).get().plugins, cx.try_global::<PluginRegistry>())
    }

    fn of(plugins: &PluginsConfig, registry: Option<&PluginRegistry>) -> Self {
        Self(RELEASES.iter().enumerate().filter(|(_, (id, _))| enabled(id, plugins, registry)).fold(0, |bits, (i, _)| bits | 1 << i))
    }

    /// The entries that were on in `self` and are off in `now`.
    fn switched_off(self, now: Self) -> u32 {
        self.0 & !now.0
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
}
