//! The lock screen's configurable look (`[lock]`, `datetime.lock_*`).
//!
//! The locker is its own process, so what only the shell knows (track
//! playing, unread notifications, current weather) is handed over as a
//! snapshot in environment variables when the shell starts it; the battery
//! is read live from sysfs.

#[cfg(any(test, not(target_os = "freebsd")))]
use std::path::Path;
use std::path::PathBuf;
use std::sync::Mutex;

use mandara_config::ShellConfig;
use mandara_config::desktop::{LockBackground, LockClockStyle, LockConfig};

/// Environment variables carrying the shell's snapshot to the locker.
pub const MEDIA_ENV: &str = "MANDARA_LOCK_MEDIA";
pub const NOTIFICATIONS_ENV: &str = "MANDARA_LOCK_NOTIFICATIONS";
pub const WEATHER_ENV: &str = "MANDARA_LOCK_WEATHER";
/// sysfs power supplies (batteries report `type` = `Battery`).
#[cfg(not(target_os = "freebsd"))]
const POWER_SUPPLY: &str = "/sys/class/power_supply";
/// Blur radius → Gaussian sigma on the 480 px working copy (the default
/// 28 px radius gives the original 7.0 sigma).
const BLUR_SIGMA_PER_PX: f32 = 0.25;

/// What the shell last saw, for the next locker it starts.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Snapshot {
    pub media: Option<String>,
    pub notifications: usize,
    pub weather: Option<String>,
}

static SNAPSHOT: Mutex<Option<Snapshot>> = Mutex::new(None);

/// Records the shell's current state (shell process).
pub fn set_snapshot(s: Snapshot) {
    if let Ok(mut slot) = SNAPSHOT.lock() {
        *slot = Some(s);
    }
}

/// Passes the snapshot to a locker command.
pub fn export(cmd: &mut std::process::Command) {
    let Some(s) = SNAPSHOT.lock().ok().and_then(|s| s.clone()) else { return };
    if let Some(m) = &s.media {
        cmd.env(MEDIA_ENV, m);
    }
    cmd.env(NOTIFICATIONS_ENV, s.notifications.to_string());
    if let Some(w) = &s.weather {
        cmd.env(WEATHER_ENV, w);
    }
}

/// More of a track than any lock screen has room for.
const MAX_PLAYING_CHARS: usize = 1000;

/// The track for the lock screen, `title — artist`. A player can send names
/// of any length: a locker isn't started with a variable over 128 KiB, and
/// would lay a long one out before its first frame.
fn playing_line(title: &str, artist: &str) -> String {
    let dash = if artist.is_empty() { "" } else { " — " };
    let mut chars = title.chars().chain(dash.chars()).chain(artist.chars());
    let mut line: String = chars.by_ref().take(MAX_PLAYING_CHARS).collect();
    if chars.next().is_some() {
        line.push('…');
    }
    line
}

/// Keeps the snapshot current from the hub (shell process).
pub fn init(cx: &mut gpui::App) {
    let hub = crate::hub::hub(cx);
    let update = |hub: &crate::hub::Hub, cfg: &ShellConfig| {
        let media = hub.media.as_ref().filter(|m| m.status == mandara_services::PlaybackStatus::Playing && !m.title.is_empty()).map(|m| playing_line(&m.title, &m.artist));
        let weather = hub.weather.weather.as_ref().map(|w| cfg.units().format_temperature(w.temp));
        set_snapshot(Snapshot { media, notifications: hub.notifications.unread(), weather });
    };
    update(hub.read(cx), &crate::state::config(cx).read(cx).snapshot());
    cx.observe(&hub, move |hub, cx| update(hub.read(cx), &crate::state::config(cx).read(cx).snapshot())).detach();
}

/// Battery `(percent, charging)` of the first system battery.
#[cfg(not(target_os = "freebsd"))]
pub fn battery() -> Option<(u8, bool)> {
    battery_in(Path::new(POWER_SUPPLY))
}

/// FreeBSD: the ACPI battery sysctls.
#[cfg(target_os = "freebsd")]
pub fn battery() -> Option<(u8, bool)> {
    use mandara_services::power::ChargeState;
    mandara_services::freebsd::acpi::level().map(|(pct, state)| (pct, state.is_charging() || state == ChargeState::FullyCharged))
}

#[cfg(any(test, not(target_os = "freebsd")))]
fn battery_in(root: &Path) -> Option<(u8, bool)> {
    let mut entries: Vec<PathBuf> = std::fs::read_dir(root).ok()?.flatten().map(|e| e.path()).collect();
    entries.sort();
    entries.into_iter().find_map(|dir| {
        let kind = std::fs::read_to_string(dir.join("type")).ok()?;
        // Peripheral batteries (mice, headsets) report `scope` = Device.
        let device = std::fs::read_to_string(dir.join("scope")).is_ok_and(|s| s.trim() == "Device");
        if kind.trim() != "Battery" || device {
            return None;
        }
        let capacity: u8 = std::fs::read_to_string(dir.join("capacity")).ok()?.trim().parse().ok()?;
        let status = std::fs::read_to_string(dir.join("status")).unwrap_or_default();
        Some((capacity.min(100), matches!(status.trim(), "Charging" | "Full")))
    })
}

/// Everything the lock screen draws beyond its fixed parts.
#[derive(Clone, Debug)]
pub struct LockLook {
    pub cfg: LockConfig,
    pub widget_fonts: crate::backdrop::paint::FontNames,
    /// Clock / date strftime patterns (validated when drawn).
    pub time_pattern: String,
    pub date_pattern: Option<String>,
    pub clock_24h: bool,
    /// A custom time pattern is set (automatic 12-hour clocks draw AM/PM
    /// small beside the digits instead).
    pub custom_time: bool,
    pub snapshot: Snapshot,
    /// Motion is reduced (the shell's motion settings): no pops or fades.
    pub reduced_motion: bool,
}

impl Default for LockLook {
    fn default() -> Self {
        Self { cfg: LockConfig::default(), widget_fonts: widget_fonts(&mandara_config::TypographyConfig::default()), time_pattern: "%H:%M".into(), date_pattern: None, clock_24h: true, custom_time: false, snapshot: Snapshot::default(), reduced_motion: false }
    }
}

fn widget_fonts(t: &mandara_config::TypographyConfig) -> crate::backdrop::paint::FontNames {
    let mut names = crate::backdrop::paint::FontNames::new(&t.ui_font, &t.display_font, &t.arabic_font, &t.mono_font);
    names.fallbacks = t.fallback_fonts.clone();
    names.widgets = mandara_config::TypographyConfig::or(&t.widgets_font, &t.display_font).to_string();
    names
}

impl LockLook {
    /// From the config plus the snapshot in this process's environment.
    pub fn from_config(cfg: &ShellConfig) -> Self {
        let env = |k: &str| std::env::var(k).ok().filter(|v| !v.trim().is_empty());
        let custom_date = cfg.datetime.lock_date_format.trim();
        Self {
            cfg: {
                let mut lock = cfg.lock.clone();
                lock.design = cfg.lock_design();
                lock.widgets.normalize();
                lock
            },
            widget_fonts: widget_fonts(&cfg.drawn_typography()),
            time_pattern: cfg.datetime.lock_time_pattern(cfg.general.clock_24h),
            date_pattern: (!custom_date.is_empty()).then(|| custom_date.to_string()),
            clock_24h: cfg.general.clock_24h,
            custom_time: !cfg.datetime.lock_time_format.trim().is_empty(),
            snapshot: Snapshot {
                media: env(MEDIA_ENV).filter(|_| cfg.lock.show_media),
                notifications: env(NOTIFICATIONS_ENV).and_then(|n| n.parse().ok()).filter(|_| cfg.lock.show_notifications).unwrap_or(0),
                weather: env(WEATHER_ENV).filter(|_| cfg.lock.show_weather),
            },
            reduced_motion: cfg.motion.reduced(mandara_core::spring::system_reduced_motion()),
        }
    }

    /// The image behind the lock screen, if any.
    pub fn background_image(&self, wallpaper: Option<PathBuf>) -> Option<PathBuf> {
        match self.cfg.background {
            LockBackground::Wallpaper => wallpaper,
            LockBackground::Image => self.cfg.image.as_ref().map(|p| mandara_config::paths::expand_tilde(&p.to_string_lossy())).or(wallpaper),
            LockBackground::Color => None,
        }
    }

    /// Gaussian sigma for the background blur (0 = sharp).
    pub fn blur_sigma(&self) -> f32 {
        (self.cfg.blur.max(0.0) * BLUR_SIGMA_PER_PX).max(0.0)
    }

    pub fn stacked(&self) -> bool {
        self.cfg.clock_style == LockClockStyle::Stacked
    }

    pub fn compact(&self) -> bool {
        self.cfg.clock_style == LockClockStyle::Compact
    }

    /// Dwell before a typed character's shape morphs into a dot in
    /// `shapes-to-dots` mode.
    pub fn password_shape_hold(&self) -> std::time::Duration {
        std::time::Duration::from_millis(u64::from(self.cfg.password_shape_hold_ms()))
    }

    /// Heading above the password field: custom greeting (`{user}` expands
    /// to `display_name`) or `display_name` when empty.
    pub fn resolved_greeting(&self, display_name: &str) -> String {
        let custom = self.cfg.greeting.trim();
        if custom.is_empty() { display_name.to_string() } else { custom.replace("{user}", display_name) }
    }

    /// Custom placeholder in the empty password field (`None` uses default).
    pub fn custom_prompt(&self) -> Option<&str> {
        let prompt = self.cfg.prompt_text.trim();
        (!prompt.is_empty()).then_some(prompt)
    }

    /// What stands under the clock, in reading order: weather, now playing and
    /// notifications. The flag marks the track, the one text that can be long.
    pub fn info_parts(&self) -> smallvec::SmallVec<[(String, bool); 3]> {
        let snap = &self.snapshot;
        let count = (snap.notifications > 0).then(|| crate::plugins::notifications::count_label(snap.notifications));
        let track = snap.media.as_ref().map(|m| format!("♪ {m}"));
        [(snap.weather.clone(), false), (track, true), (count, false)].into_iter().filter_map(|(text, track)| Some((text?, track))).collect()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Linux starts no program with a variable of 128 KiB, so a player's
    /// endless title would leave the session without its lock screen.
    #[test]
    fn an_endless_title_still_starts_the_locker() {
        assert_eq!(playing_line("Low Tide at Dusk", "Harbor Lights"), "Low Tide at Dusk — Harbor Lights");
        assert_eq!(playing_line("Low Tide at Dusk", ""), "Low Tide at Dusk");
        let full = "م".repeat(MAX_PLAYING_CHARS);
        assert_eq!(playing_line(&full, ""), full);
        for line in [playing_line(&"م".repeat(100_000), "Harbor Lights"), playing_line("a", &"b".repeat(200_000))] {
            assert_eq!(line.chars().count(), MAX_PLAYING_CHARS + 1);
            assert!(line.ends_with('…'));
            let status = std::process::Command::new("true").env(MEDIA_ENV, &line).status();
            assert!(status.is_ok_and(|s| s.success()));
        }
    }

    #[test]
    fn background_choice_and_blur() {
        let mut look = LockLook::default();
        let wp = Some(PathBuf::from("/w.jpg"));
        assert_eq!(look.background_image(wp.clone()), wp);
        look.cfg.background = LockBackground::Color;
        assert_eq!(look.background_image(wp.clone()), None);
        look.cfg.background = LockBackground::Image;
        assert_eq!(look.background_image(wp.clone()), wp, "no image chosen → wallpaper");
        look.cfg.image = Some("/lock.png".into());
        assert_eq!(look.background_image(wp), Some("/lock.png".into()));
        // A light blur by default, so the wallpaper still shows.
        let sigma = LockLook::default().blur_sigma();
        assert!((sigma - mandara_config::desktop::defaults::LOCK_BLUR_PX * BLUR_SIGMA_PER_PX).abs() < 1e-4 && sigma < 7.0, "default blur {sigma}");
    }

    #[test]
    fn the_info_line_holds_what_is_known() {
        let mut look = LockLook::default();
        assert!(look.info_parts().is_empty());
        look.snapshot = Snapshot { media: Some("Song — Artist".into()), notifications: 3, weather: Some("23°C".into()) };
        let parts = look.info_parts();
        assert_eq!(parts[..2], [("23°C".to_string(), false), ("♪ Song — Artist".to_string(), true)]);
        assert!(parts[2].0.contains('3') && !parts[2].1);
    }

    #[test]
    fn reads_the_system_battery_only() {
        let dir = std::env::temp_dir().join(format!("mandara-ps-{}", std::process::id()));
        let mouse = dir.join("hidpp_battery_0");
        let bat = dir.join("BAT0");
        for (d, kind) in [(&mouse, "Battery"), (&bat, "Battery")] {
            std::fs::create_dir_all(d).unwrap();
            std::fs::write(d.join("type"), format!("{kind}\n")).unwrap();
        }
        std::fs::write(mouse.join("scope"), "Device\n").unwrap();
        std::fs::write(mouse.join("capacity"), "12\n").unwrap();
        std::fs::write(bat.join("capacity"), "81\n").unwrap();
        std::fs::write(bat.join("status"), "Charging\n").unwrap();
        assert_eq!(battery_in(&dir), Some((81, true)));
        std::fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn greeting_prompt_and_shape_hold_respect_defaults_and_custom_text() {
        let mut look = LockLook::default();
        assert_eq!(look.resolved_greeting("Hamdi"), "Hamdi");
        assert_eq!(look.custom_prompt(), None);
        assert_eq!(look.password_shape_hold(), std::time::Duration::from_millis(u64::from(mandara_config::desktop::defaults::LOCK_SHAPE_HOLD_MS)));
        look.cfg.greeting = "Welcome back, {user}".into();
        look.cfg.prompt_text = "  Unlock key  ".into();
        look.cfg.password_shape_ms = 50; // clamped below range min
        assert_eq!(look.resolved_greeting("Hamdi"), "Welcome back, Hamdi");
        assert_eq!(look.custom_prompt(), Some("Unlock key"));
        assert_eq!(look.password_shape_hold(), std::time::Duration::from_millis(u64::from(mandara_config::desktop::defaults::LOCK_SHAPE_HOLD_RANGE.0)));
    }
}
