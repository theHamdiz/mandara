//! Privacy center: a first-party plugin, on by default. It owns Studio →
//! Privacy (offline mode, what the privacy indicators watch and the apps
//! they never report) and the privacy monitor that watches the
//! microphone, the camera and screen sharing for the Privacy indicators
//! plugin's bar chip and the privacy pill.
//!
//! Switched off or removed, the privacy monitor stops watching for the
//! indicators and Studio's page offers the plugin instead. Saved settings
//! are kept. Offline mode is a safety switch, so it keeps its saved value
//! while the plugin is off: switching the plugin off never lets Mandara go
//! back online.
//!
//! Two other features follow screen sharing on their own and are
//! unaffected: Presentation mode set to follow sharing, and Notifications'
//! "While sharing the screen" do not disturb. While either is on, the
//! screen, and only the screen, is still watched for it ([`Watch`]). Do
//! not disturb watches only once that switch was turned on: never chosen
//! (and after an upgrade, where every save had written the old default),
//! it quiets for sharing watched anyway but starts no watch.
//! Presentation mode's watch still shows the "Screen sharing" notice (and
//! the Privacy chip, where placed); do not disturb's alone stays silent.

use mandara_config::alerts::PrivacyConfig;
use mandara_config::{PluginsConfig, ShellConfig};
use mandara_i18n::tk;
use mandara_plugins::{PluginInstance, PluginManifest, PluginRegistry};

pub const ID: &str = "privacy-center";

pub fn register(r: &mut PluginRegistry) {
    r.register(PluginManifest::builtin(ID, tk("Privacy center"), tk("Offline mode, and what the privacy indicators watch and ignore"), None), |_, _, _| PluginInstance::empty());
}

/// Whether the plugin is on in `plugins`, readable where the registry
/// isn't. It ships switched on, so only switching it off or removing it
/// turns it off.
pub fn on(plugins: &PluginsConfig) -> bool {
    !plugins.disabled.iter().any(|d| d == ID) && !plugins.is_removed(ID)
}

/// Whether the privacy monitor may run: the indicators plugin shows what
/// it finds, this plugin owns the watching. Both must be on.
pub fn monitor_allowed(registry: Option<&PluginRegistry>, plugins: &PluginsConfig) -> bool {
    on(plugins) && registry.is_none_or(|r| r.is_enabled(super::privacy::ID, plugins) && r.is_enabled(ID, plugins))
}

/// What the privacy monitor watches and who for (`alerts::configure_privacy`
/// runs it; Studio → Privacy describes it).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Watch {
    /// The indicators watch the devices chosen in `[privacy]`: Privacy
    /// center and the indicators plugin are on, the indicators setting is
    /// on and at least one device is chosen.
    pub indicators: bool,
    /// Presentation mode follows screen sharing.
    pub presentation: bool,
    /// Notifications' "While sharing the screen" was switched on (an unset
    /// one quiets only for sharing watched anyway).
    pub dnd: bool,
}

impl Watch {
    /// What `cfg` has watched, for the shell and for Studio's page alike.
    /// `indicators_on`: [`monitor_allowed`]. `presentation`:
    /// `presentation::watches_screen_share`.
    pub fn of(indicators_on: bool, presentation: bool, cfg: &ShellConfig) -> Self {
        Self::new(indicators_on, presentation, cfg.notifications.dnd_watches_screen_share(), &cfg.privacy)
    }

    /// `dnd`: Notifications' "While sharing the screen" was switched on.
    pub fn new(indicators_on: bool, presentation: bool, dnd: bool, privacy: &PrivacyConfig) -> Self {
        let indicators = indicators_on && privacy.indicators && (privacy.microphone || privacy.camera || privacy.screen_share);
        Self { indicators, presentation, dnd }
    }

    /// The monitor's settings, or `None` when nothing is watched. Without
    /// the indicators, only the screen is.
    pub fn monitor(&self, privacy: &PrivacyConfig) -> Option<PrivacyConfig> {
        let screen = self.presentation || self.dnd;
        match (self.indicators, screen) {
            (true, true) => Some(PrivacyConfig { screen_share: true, ..privacy.clone() }),
            (true, false) => Some(privacy.clone()),
            (false, true) => Some(PrivacyConfig { indicators: true, microphone: false, camera: false, screen_share: true, ..privacy.clone() }),
            (false, false) => None,
        }
    }

    /// The indicators watch the screen themselves.
    pub fn indicators_watch_screen(&self, privacy: &PrivacyConfig) -> bool {
        self.indicators && privacy.screen_share
    }

    /// Screen sharing shows (notices, the chip, the panel) when the
    /// indicators watch the screen or Presentation mode follows it. A watch
    /// only for do not disturb is silent: it only quiets notifications.
    /// The microphone and camera are only ever watched for the indicators.
    pub fn screen_shown(&self, privacy: &PrivacyConfig) -> bool {
        self.presentation || self.indicators_watch_screen(privacy)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn registry() -> PluginRegistry {
        let mut r = PluginRegistry::default();
        super::super::register_builtin(&mut r);
        r
    }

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
    fn the_monitor_needs_both_the_center_and_the_indicators() {
        let r = registry();
        let mut plugins = PluginsConfig::default();
        // Fresh install: the center is on, the indicators chip is opt-in.
        assert!(r.is_enabled(ID, &plugins));
        assert!(!monitor_allowed(Some(&r), &plugins));
        plugins.enabled.push(super::super::privacy::ID.into());
        assert!(monitor_allowed(Some(&r), &plugins));
        // Off: the monitor stops even with the chip on.
        plugins.disabled.push(ID.into());
        assert!(!monitor_allowed(Some(&r), &plugins));
        // Removed: the same.
        plugins.disabled.clear();
        plugins.removed.push(ID.into());
        assert!(!monitor_allowed(Some(&r), &plugins));
        assert!(!monitor_allowed(None, &plugins));
    }

    #[test]
    fn the_indicators_need_their_setting_and_a_device() {
        let privacy = PrivacyConfig::default();
        assert!(Watch::new(true, false, false, &privacy).indicators);
        assert!(!Watch::new(false, false, false, &privacy).indicators, "the plugins are off");
        assert!(!Watch::new(true, false, false, &PrivacyConfig { indicators: false, ..privacy.clone() }).indicators);
        let none = PrivacyConfig { microphone: false, camera: false, screen_share: false, ..privacy.clone() };
        assert!(!Watch::new(true, false, false, &none).indicators, "no device chosen");
    }

    #[test]
    fn presentation_mode_and_do_not_disturb_keep_watching_only_the_screen() {
        let privacy = PrivacyConfig::default();
        let watch = |indicators, presentation, dnd| Watch::new(indicators, presentation, dnd, &privacy);
        assert_eq!(watch(true, false, false).monitor(&privacy), Some(privacy.clone()));
        // Privacy center (or the indicators) off: nothing is watched…
        assert_eq!(watch(false, false, false).monitor(&privacy), None);
        // …unless Presentation mode or do not disturb follows screen
        // sharing: then only the screen, never the microphone or camera.
        for (presentation, dnd) in [(true, false), (false, true), (true, true)] {
            let w = watch(false, presentation, dnd);
            let cfg = w.monitor(&privacy).expect("the screen is watched");
            assert!(cfg.indicators && cfg.screen_share && !cfg.microphone && !cfg.camera);
            assert!(!w.indicators_watch_screen(&privacy));
        }
        // With the indicators on, it adds the screen to what they watch.
        let quiet = PrivacyConfig { screen_share: false, ..privacy.clone() };
        let w = Watch::new(true, false, true, &quiet);
        assert!(w.monitor(&quiet).is_some_and(|c| c.screen_share && c.microphone));
        assert!(!w.indicators_watch_screen(&quiet));
    }

    #[test]
    fn only_do_not_disturb_watches_silently() {
        let privacy = PrivacyConfig::default();
        assert!(!Watch::new(false, false, true, &privacy).screen_shown(&privacy));
        assert!(Watch::new(false, true, true, &privacy).screen_shown(&privacy));
        assert!(Watch::new(true, false, true, &privacy).screen_shown(&privacy));
        // The indicators watch the microphone and camera but not the
        // screen: the screen watched for do not disturb stays silent.
        let no_screen = PrivacyConfig { screen_share: false, ..privacy.clone() };
        assert!(!Watch::new(true, false, true, &no_screen).screen_shown(&no_screen));
        assert!(Watch::new(true, true, true, &no_screen).screen_shown(&no_screen));
    }

    /// An upgrade must not start a watch nobody chose: "While sharing the
    /// screen" left unset watches nothing by itself, still quiets for
    /// sharing that Privacy center watches, and watches once switched on.
    #[test]
    fn only_a_chosen_do_not_disturb_starts_the_screen_watch() {
        let parse = |text: &str| mandara_config::store::parse_text(text).expect("a config");
        // Before: Privacy watches no screen, Presentation doesn't follow.
        let quiet = "[privacy]\nscreen_share = false\nmicrophone = false\ncamera = false\n";
        let omitted = parse(quiet);
        assert_eq!(Watch::of(true, false, &omitted).monitor(&omitted.privacy), None, "no watch for an unchosen switch");
        // An older config wrote the default `true` on every save.
        let upgraded = parse(&format!("{quiet}[notifications]\ndnd_screen_share = true\n"));
        assert_eq!(upgraded.notifications.dnd_screen_share, None);
        assert_eq!(Watch::of(true, false, &upgraded).monitor(&upgraded.privacy), None, "an upgrade starts no watch");
        // Switched on, it watches the screen (only).
        let mut chosen = omitted.clone();
        chosen.notifications.dnd_screen_share = Some(true);
        let watched = Watch::of(false, false, &chosen).monitor(&chosen.privacy).expect("watched for do not disturb");
        assert!(watched.screen_share && !watched.microphone && !watched.camera);
        assert!(chosen.notifications.dnd_on_screen_share());
        // Unset, with Privacy watching the screen: it still follows shares.
        let privacy_on = parse("");
        assert_eq!(privacy_on.notifications.dnd_screen_share, None);
        let w = Watch::of(true, false, &privacy_on);
        assert!(!w.dnd && w.monitor(&privacy_on.privacy).is_some_and(|m| m.screen_share));
        assert!(privacy_on.notifications.dnd_on_screen_share(), "sharing watched anyway still quiets");
        // Switched off, it never quiets.
        let mut off = privacy_on.clone();
        off.notifications.dnd_screen_share = Some(false);
        assert!(!off.notifications.dnd_on_screen_share() && !Watch::of(true, false, &off).dnd);
    }

    #[test]
    fn switching_it_off_keeps_offline_mode_and_the_saved_settings() {
        let mut cfg = mandara_config::ShellConfig::default();
        cfg.general.offline = true;
        cfg.privacy.ignore_microphone.push("assistant".into());
        let before = cfg.clone();
        mandara_plugins::lifecycle::set_enabled(&mut cfg, ID, "Privacy center", false, None).unwrap();
        assert!(!on(&cfg.plugins));
        assert!(cfg.general.offline, "switching the plugin off never turns offline mode off");
        assert_eq!(cfg.privacy, before.privacy);
    }
}
