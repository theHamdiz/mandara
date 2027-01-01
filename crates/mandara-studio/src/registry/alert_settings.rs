//! Registry entries for Notifications, On-screen displays, Privacy and the
//! audio additions (volume step, over-amplification, media players, shell
//! sounds). The bespoke parts (notification rules, ignore lists, device
//! names, per-app outputs) live in `app/{notifications,osd,audio}_page.rs`.

use mandara_config::{BarPosition, ShellConfig};
use mandara_i18n::tk;

use super::{Control, Section, Setting, s};

const POSITIONS: &[(&str, &str)] = &[
    ("top-left", tk("Top left")),
    ("top-center", tk("Top center")),
    ("top-right", tk("Top right")),
    ("bottom-left", tk("Bottom left")),
    ("bottom-center", tk("Bottom center")),
    ("bottom-right", tk("Bottom right")),
];
const URGENCIES: &[(&str, &str)] = &[
    ("low", tk("Everything")),
    ("normal", tk("Normal and critical")),
    ("critical", tk("Critical only")),
];
pub const OSD_POSITIONS: &[(&str, &str)] = &[
    ("bottom", tk("Bottom")),
    ("top", tk("Top")),
    ("center", tk("Center")),
    ("left", tk("Left (vertical)")),
    ("right", tk("Right (vertical)")),
];

/// Group names (the bespoke pages pick rows by them).
pub const POPUPS: &str = tk("Popups");
pub const TIMEOUTS: &str = tk("How long popups stay");
/// What a popup shows (app name, actions, text).
pub const POPUP_CONTENT: &str = tk("Popup content");
pub const DND: &str = tk("Do not disturb");
pub const HISTORY: &str = tk("History");
pub const SERVER: &str = tk("Notification server");
/// `notifications.design` and `osd.design`, in their `ALL`'s order.
pub(crate) const NOTIFICATION_DESIGN: &[(&str, &str)] = &[("classic", tk("Classic")), ("strip", tk("Header strip"))];
pub(crate) const OSD_DESIGN: &[(&str, &str)] = &[("classic", tk("Classic")), ("filled", tk("Filled"))];
pub const TRY: &str = tk("Try it");
pub const OSD_LOOK: &str = tk("Display");
pub const OSD_KINDS: &str = tk("Show for");
pub const INDICATORS: &str = tk("Indicators");
pub const VOLUME: &str = tk("Volume");
pub const PLAYERS: &str = tk("Media players");
pub const SOUNDS: &str = tk("Sounds");
pub const SOUND_EVENTS: &str = tk("Play a sound for");

pub fn entries() -> Vec<Setting> {
    use Control::*;
    use Section::*;
    let slider = |min: f64, max: f64, step: f64, unit: &'static str| Slider {
        min,
        max,
        step,
        unit,
    };
    vec![
        // Notifications
        s(
            Notifications,
            POPUPS,
            "/notifications/design",
            tk("Card design"),
            tk("How notifications look, popping up and in the history"),
            Choice(NOTIFICATION_DESIGN),
        ),
        s(
            Notifications,
            POPUPS,
            "/notifications/position",
            tk("Position"),
            tk("Where popups stack; they always stay clear of the bar"),
            Choice(POSITIONS),
        ),
        s(
            Notifications,
            POPUPS,
            "/notifications/max_visible",
            tk("Popups at once"),
            tk("More wait their turn; all of them are in the history"),
            slider(1.0, 8.0, 1.0, ""),
        ),
        s(
            Notifications,
            POPUPS,
            "/notifications/width",
            tk("Width"),
            tk("Popup width"),
            slider(
                f64::from(mandara_config::alerts::defaults::TOAST_MIN_WIDTH_PX),
                560.0,
                4.0,
                " px",
            ),
        ),
        s(
            Notifications,
            POPUPS,
            "/notifications/scale",
            tk("Size"),
            tk("Scales popup text, icons and spacing"),
            slider(0.75, 1.5, 0.05, "×"),
        ),
        s(
            Notifications,
            POPUPS,
            "/notifications/opacity",
            tk("Background opacity"),
            tk("Lower lets windows show through popups"),
            slider(0.3, 1.0, 0.05, ""),
        ),
        s(
            Notifications,
            POPUPS,
            "/notifications/over_fullscreen",
            tk("Show over fullscreen apps"),
            tk("Popups appear above games and videos in fullscreen"),
            Toggle,
        ),
        s(
            Notifications,
            POPUPS,
            "/notifications/joined",
            tk("Join the bar"),
            tk(
                "Popups hang from the bar in its colour, as one piece with it; on an edge without the bar, from the screen edge",
            ),
            Toggle,
        ),
        s(
            Notifications,
            POPUP_CONTENT,
            "/notifications/show_app_name",
            tk("App name"),
            tk("The sending app's name above the title"),
            Toggle,
        ),
        s(
            Notifications,
            POPUP_CONTENT,
            "/notifications/show_actions",
            tk("Action buttons"),
            tk("Buttons apps attach, like Reply or Open"),
            Toggle,
        ),
        s(
            Notifications,
            POPUP_CONTENT,
            "/notifications/click_action",
            tk("Click opens the app"),
            tk("Clicking a popup runs its default action"),
            Toggle,
        ),
        s(
            Notifications,
            POPUP_CONTENT,
            "/notifications/compact",
            tk("Compact"),
            tk("One line of body text in popups"),
            Toggle,
        ),
        s(
            Notifications,
            POPUP_CONTENT,
            "/notifications/markup",
            tk("Rich text"),
            tk("Bold, italic and links in notification text"),
            Toggle,
        ),
        s(
            Notifications,
            POPUP_CONTENT,
            "/notifications/privacy",
            tk("Hide message text in popups"),
            tk("Popups show the app and title only; open the notification center to read"),
            Toggle,
        ),
        s(
            Notifications,
            TIMEOUTS,
            "/notifications/progress_bar",
            tk("Countdown line"),
            tk("A thin line along a popup's edge shows the time left"),
            Toggle,
        ),
        s(
            Notifications,
            TIMEOUTS,
            "/notifications/pause_on_hover",
            tk("Pause on hover"),
            tk("A popup under the pointer doesn't time out"),
            Toggle,
        ),
        s(
            Notifications,
            TIMEOUTS,
            "/notifications/timeout_low",
            tk("Low urgency"),
            tk("Seconds on screen; 0 keeps it until you close it"),
            slider(0.0, 30.0, 0.5, " s"),
        ),
        s(
            Notifications,
            TIMEOUTS,
            "/notifications/timeout_normal",
            tk("Normal"),
            tk("Seconds on screen; 0 keeps it until you close it"),
            slider(0.0, 30.0, 0.5, " s"),
        ),
        s(
            Notifications,
            TIMEOUTS,
            "/notifications/timeout_critical",
            tk("Critical"),
            tk("Seconds on screen; 0 keeps it until you close it"),
            slider(0.0, 60.0, 1.0, " s"),
        ),
        s(
            Notifications,
            TIMEOUTS,
            "/notifications/respect_app_timeout",
            tk("Let apps choose"),
            tk("Use the time an app asks for instead of the values above"),
            Toggle,
        ),
        s(
            Notifications,
            DND,
            "/notifications/dnd_allow_critical",
            tk("Critical alerts break through"),
            tk("Critical notifications still pop up while do not disturb is on"),
            Toggle,
        ),
        s(
            Notifications,
            DND,
            "/notifications/dnd_screen_share",
            tk("While sharing the screen"),
            tk(
                "Quiet while your screen is shared or recorded: by Mandara's recorder, or through the screen-cast portal while something watches it (Privacy center, Presentation mode or “Watch for screen sharing”). Applies to shares that start after it's on and the shell is running",
            ),
            Toggle,
        ),
        s(
            Notifications,
            DND,
            "/notifications/dnd_watch_screen_share",
            tk("Watch for screen sharing"),
            tk(
                "Lets Notifications watch the screen-cast portal themselves, so any app sharing your screen turns do not disturb on, even with Privacy center and Presentation mode not watching. Off until you switch it on; only the screen is watched",
            ),
            Toggle,
        ),
        s(
            Notifications,
            DND,
            "/notifications/dnd_fullscreen",
            tk("While a fullscreen app is focused"),
            tk("Quiet during games, videos and presentations"),
            Toggle,
        ),
        s(
            Notifications,
            DND,
            "/notifications/quiet_hours",
            tk("Quiet hours"),
            tk("Do not disturb every day between the times below"),
            Toggle,
        ),
        s(
            Notifications,
            DND,
            "/notifications/quiet_from",
            tk("From"),
            tk("Quiet hours start"),
            Time,
        ),
        s(
            Notifications,
            DND,
            "/notifications/quiet_to",
            tk("Until"),
            tk("Quiet hours end"),
            Time,
        ),
        s(
            Notifications,
            HISTORY,
            "/notifications/history",
            tk("Keep a history"),
            tk("Closed popups stay in the notification center"),
            Toggle,
        ),
        s(
            Notifications,
            HISTORY,
            "/notifications/history_swipe",
            tk("Swipe to dismiss"),
            tk("Drag a history card left or right to remove it"),
            Toggle,
        ),
        s(
            Notifications,
            HISTORY,
            "/notifications/history_swipe_px",
            tk("Swipe distance"),
            tk("How far a history card travels before it is dismissed"),
            slider(
                f64::from(mandara_config::alerts::HISTORY_SWIPE_RANGE.0),
                f64::from(mandara_config::alerts::HISTORY_SWIPE_RANGE.1),
                4.0,
                " px",
            ),
        ),
        s(
            Notifications,
            HISTORY,
            "/notifications/history_max",
            tk("Entries kept"),
            tk("The oldest go first"),
            slider(10.0, 1000.0, 10.0, ""),
        ),
        s(
            Notifications,
            HISTORY,
            "/notifications/history_max_age_hours",
            tk("Forget after"),
            tk("Hours; 0 keeps them until you clear them"),
            slider(0.0, 720.0, 1.0, " h"),
        ),
        s(
            Notifications,
            HISTORY,
            "/notifications/history_low",
            tk("Keep low-urgency ones"),
            tk("Off: low-urgency notifications vanish when their popup closes"),
            Toggle,
        ),
        s(
            Notifications,
            HISTORY,
            "/notifications/keep_dismissed",
            tk("Closing a popup keeps it"),
            tk("The × on a popup only hides it; it stays in the history"),
            Toggle,
        ),
        s(
            Notifications,
            HISTORY,
            "/notifications/dedupe",
            tk("Fold repeats"),
            tk("The same message from the same app replaces the earlier one with a ×2 badge"),
            Toggle,
        ),
        s(
            Notifications,
            POPUPS,
            "/notifications/min_urgency",
            tk("Pop up for"),
            tk("Below this, notifications go straight to the history"),
            Choice(URGENCIES),
        ),
        s(
            Notifications,
            SERVER,
            "/notifications/daemon",
            tk("Mandara handles notifications"),
            tk(
                "Off lets another daemon (mako, swaync, dunst) take over; Mandara releases the name at once",
            ),
            Toggle,
        ),
        s(
            Notifications,
            TRY,
            "/notifications/timeout_low",
            tk("Low urgency"),
            tk("Send a sample notification"),
            Command {
                button: tk("Send"),
                args: &["notifications", "send", "--low", "Mandara", "A quiet note"],
            },
        ),
        s(
            Notifications,
            TRY,
            "/notifications/timeout_normal",
            tk("Normal"),
            tk("Send a sample notification"),
            Command {
                button: tk("Send"),
                args: &["notifications", "send", "Mandara", "Something happened"],
            },
        ),
        s(
            Notifications,
            TRY,
            "/notifications/timeout_critical",
            tk("Critical"),
            tk("Send a sample notification"),
            Command {
                button: tk("Send"),
                args: &[
                    "notifications",
                    "send",
                    "--critical",
                    "Mandara",
                    "This needs you",
                ],
            },
        ),
        // On-screen displays
        s(
            Osd,
            OSD_LOOK,
            "/general/osd",
            tk("Show on-screen displays"),
            tk("A brief pill when volume, brightness, keyboard layout and more change"),
            Toggle,
        ),
        s(
            Osd,
            OSD_LOOK,
            "/osd/hide_plasma",
            tk("Hide Plasma's own pills"),
            tk("Turns off Plasma's volume and brightness pills, so only these show. Turning this off brings them back"),
            Toggle,
        ),
        s(
            Osd,
            OSD_LOOK,
            "/osd/design",
            tk("Design"),
            tk("How a level, a switch or a message is shown"),
            Choice(OSD_DESIGN),
        ),
        s(
            Osd,
            OSD_LOOK,
            "/general/osd_position",
            tk("Position"),
            tk("Always clear of the bar; left and right draw a vertical pill"),
            Choice(OSD_POSITIONS),
        ),
        s(
            Osd,
            OSD_LOOK,
            "/osd/hold_ms",
            tk("Stays for"),
            tk("After the last change"),
            slider(500.0, 5000.0, 100.0, " ms"),
        ),
        s(
            Osd,
            OSD_LOOK,
            "/osd/scale",
            tk("Size"),
            tk("Scales the pill"),
            slider(0.6, 1.8, 0.05, "×"),
        ),
        s(
            Osd,
            OSD_LOOK,
            "/osd/opacity",
            tk("Background opacity"),
            tk("Lower lets windows show through"),
            slider(0.3, 1.0, 0.05, ""),
        ),
        s(
            Osd,
            OSD_LOOK,
            "/osd/show_value",
            tk("Show the value"),
            tk("The percentage next to level bars"),
            Toggle,
        ),
        s(
            Osd,
            OSD_LOOK,
            "/osd/offset_x",
            tk("Horizontal offset"),
            tk("Extra distance from the left / right edge"),
            slider(0.0, 200.0, 2.0, " px"),
        ),
        s(
            Osd,
            OSD_LOOK,
            "/osd/offset_y",
            tk("Vertical offset"),
            tk("Extra distance from the top / bottom edge (centre: moves it down)"),
            slider(-200.0, 200.0, 2.0, " px"),
        ),
        s(
            Osd,
            OSD_KINDS,
            "/osd/kinds/volume",
            tk("Volume"),
            tk("Output volume and mute"),
            Toggle,
        ),
        s(
            Osd,
            OSD_KINDS,
            "/osd/kinds/microphone",
            tk("Microphone"),
            tk("Microphone mute"),
            Toggle,
        ),
        s(
            Osd,
            OSD_KINDS,
            "/osd/kinds/output_device",
            tk("Sound output"),
            tk("Switching speakers / headphones"),
            Toggle,
        ),
        s(
            Osd,
            OSD_KINDS,
            "/osd/kinds/brightness",
            tk("Brightness"),
            tk("Screen backlight"),
            Toggle,
        ),
        s(
            Osd,
            OSD_KINDS,
            "/osd/kinds/keyboard_backlight",
            tk("Keyboard backlight"),
            tk("Laptops with a lit keyboard"),
            Toggle,
        ),
        s(
            Osd,
            OSD_KINDS,
            "/osd/kinds/keyboard_layout",
            tk("Keyboard layout"),
            tk("Switching input languages"),
            Toggle,
        ),
        s(
            Osd,
            OSD_KINDS,
            "/osd/kinds/lock_keys",
            tk("Lock keys"),
            tk("Caps Lock, Num Lock and Scroll Lock"),
            Toggle,
        ),
        s(
            Osd,
            OSD_KINDS,
            "/osd/kinds/media",
            tk("Now playing"),
            tk("The new track when music changes"),
            Toggle,
        ),
        s(
            Osd,
            OSD_KINDS,
            "/osd/kinds/power_profile",
            tk("Power mode"),
            tk("Power saver / balanced / performance"),
            Toggle,
        ),
        s(
            Osd,
            OSD_KINDS,
            "/osd/kinds/do_not_disturb",
            tk("Do not disturb"),
            tk("Turning on and off, including automatically"),
            Toggle,
        ),
        s(
            Osd,
            OSD_KINDS,
            "/osd/kinds/night_light",
            tk("Night light"),
            tk("Turning on and off"),
            Toggle,
        ),
        s(
            Osd,
            OSD_KINDS,
            "/osd/kinds/privacy",
            tk("Privacy"),
            tk("An app starts or stops using the microphone, camera or screen"),
            Toggle,
        ),
        s(
            Osd,
            OSD_KINDS,
            "/osd/kinds/custom",
            tk("Scripts and plugins"),
            tk("`mandara msg osd show …`"),
            Toggle,
        ),
        s(
            Osd,
            TRY,
            "/osd/kinds/volume",
            tk("Volume"),
            tk("Show the volume display"),
            Command {
                button: tk("Show"),
                args: &["osd", "volume"],
            },
        ),
        s(
            Osd,
            TRY,
            "/osd/kinds/custom",
            tk("Custom"),
            tk("What scripts can show"),
            Command {
                button: tk("Show"),
                args: &[
                    "osd",
                    "show",
                    "Mandara",
                    "--icon",
                    "check",
                    "Backup finished",
                ],
            },
        ),
        // Privacy
        s(
            Privacy,
            INDICATORS,
            "/privacy/indicators",
            tk("Privacy indicators"),
            tk(
                "A bar chip (the Privacy plugin) and a pill while apps use your microphone, camera or screen",
            ),
            Toggle,
        ),
        s(
            Privacy,
            INDICATORS,
            "/privacy/microphone",
            tk("Microphone"),
            tk("Apps recording sound (meters and visualizers don't count)"),
            Toggle,
        ),
        s(
            Privacy,
            INDICATORS,
            "/privacy/camera",
            tk("Camera"),
            tk("Apps with a camera open"),
            Toggle,
        ),
        s(
            Privacy,
            INDICATORS,
            "/privacy/screen_share",
            tk("Screen sharing"),
            tk(
                "Screen casts through the desktop portal (tools that capture directly can't be seen). Applies to shares that start after it's on and the shell is running",
            ),
            Toggle,
        ),
        s(
            Privacy,
            INDICATORS,
            "/privacy/camera_poll_s",
            tk("Camera check interval"),
            tk("Only used when the system can't report camera use instantly"),
            slider(1.0, 30.0, 1.0, " s"),
        ),
        // Audio & media additions
        s(
            Audio,
            VOLUME,
            "/audio/volume_step",
            tk("Volume step"),
            tk("Volume keys, the bar's scroll and `audio volume up / down`"),
            slider(1.0, 20.0, 1.0, " %"),
        ),
        s(
            Audio,
            VOLUME,
            "/audio/overamplify",
            tk("Allow above 100 %"),
            tk(
                "Up to 150 % via Mandara's volume keys (can distort). If keys stay at 100 %, check your compositor's volume binds — stock ones often use wpctl -l 1.0.",
            ),
            Toggle,
        ),
        s(
            Audio,
            PLAYERS,
            "/media/follow_playing",
            tk("Follow the player that starts playing"),
            tk("Off: stay with the current player until it closes"),
            Toggle,
        ),
        s(
            Audio,
            SOUNDS,
            "/sounds/enabled",
            tk("Shell sounds"),
            tk("Short sounds from your sound theme for the events below"),
            Toggle,
        ),
        s(
            Audio,
            SOUNDS,
            "/sounds/theme",
            tk("Sound theme"),
            tk("A folder in /usr/share/sounds; empty follows your GTK setting"),
            Text {
                placeholder: "freedesktop",
            },
        ),
        s(
            Audio,
            SOUNDS,
            "/sounds/volume",
            tk("Volume"),
            tk("Of shell sounds only"),
            slider(0.0, 1.0, 0.05, ""),
        ),
        s(
            Audio,
            SOUNDS,
            "/sounds/mute_while_media",
            tk("Quiet while media plays"),
            tk("No shell sounds over your music or video"),
            Toggle,
        ),
        s(
            Audio,
            SOUNDS,
            "/sounds/quiet_in_dnd",
            tk("Quiet in do not disturb"),
            tk("Only sounds you cause (volume, screenshots) and battery alerts play"),
            Toggle,
        ),
        s(
            Audio,
            SOUNDS,
            "/sounds/desktop_sync",
            tk("Apply to apps"),
            tk("Applying a theme in Themes → Sounds also sets it for GTK, KDE and other apps"),
            Toggle,
        ),
        s(
            Audio,
            SOUND_EVENTS,
            "/sounds/volume_change",
            tk("Volume changes"),
            tk("A soft tick as the volume moves"),
            Toggle,
        ),
        s(
            Audio,
            SOUND_EVENTS,
            "/sounds/notification_low",
            tk("Low-urgency notifications"),
            tk("Usually silent"),
            Toggle,
        ),
        s(
            Audio,
            SOUND_EVENTS,
            "/sounds/notification",
            tk("Notifications"),
            tk("Apps can ask for their own sound"),
            Toggle,
        ),
        s(
            Audio,
            SOUND_EVENTS,
            "/sounds/notification_critical",
            tk("Critical notifications"),
            tk("A distinct alert sound"),
            Toggle,
        ),
        s(
            Audio,
            SOUND_EVENTS,
            "/sounds/charger",
            tk("Charger and battery"),
            tk("Plugging in, unplugging and low-battery alerts"),
            Toggle,
        ),
        s(
            Audio,
            SOUND_EVENTS,
            "/sounds/screenshot",
            tk("Screenshots"),
            tk("A shutter when a capture is taken"),
            Toggle,
        ),
        s(
            Audio,
            SOUND_EVENTS,
            "/sounds/login",
            tk("Logging in"),
            tk("Once per session"),
            Toggle,
        ),
        s(
            Audio,
            SOUND_EVENTS,
            "/sounds/lock",
            tk("Locking"),
            tk("Locking and unlocking the screen"),
            Toggle,
        ),
        s(
            Audio,
            SOUND_EVENTS,
            "/sounds/devices",
            tk("Devices"),
            tk("A drive plugged in or removed"),
            Toggle,
        ),
        s(
            Audio,
            SOUND_EVENTS,
            "/sounds/trash",
            tk("Emptying the Trash"),
            tk("When the Trash is emptied"),
            Toggle,
        ),
        s(
            Audio,
            SOUND_EVENTS,
            "/sounds/brightness_change",
            tk("Brightness changes"),
            tk("A soft tick as the brightness moves"),
            Toggle,
        ),
        s(
            Audio,
            SOUND_EVENTS,
            "/sounds/complete",
            tk("Finished"),
            tk("An install finishing without a notification"),
            Toggle,
        ),
    ]
}

/// Why joining popups to the bar can't apply with `cfg`'s bar and dock
/// (the setting stays saved and applies again once it can). A bottom dock
/// narrowed down to some displays leaves the others free to join.
pub fn joined_locked(cfg: &ShellConfig) -> Option<&'static str> {
    let bottom = cfg.notifications.position.is_bottom();
    if bottom && cfg.dock_bottom_clearance().is_some() && cfg.dock_on_every_output() {
        return Some(tk(
            "The dock holds the bottom edge; popups there stay cards",
        ));
    }
    let edge = if bottom {
        BarPosition::Bottom
    } else {
        BarPosition::Top
    };
    (cfg.bar().position == edge && !cfg.bar_layout().is_attached()).then_some(tk(
        "A floating bar has no edge to hang from; popups on its edge stay cards",
    ))
}

#[cfg(test)]
mod tests {
    use super::*;
    use mandara_config::ShellConfig;

    /// Both switches show exactly what is saved: "While sharing the
    /// screen" on by default (and as older builds saved it), "Watch for
    /// screen sharing" off until switched on.
    #[test]
    fn screen_share_switches_show_their_saved_values() {
        let find = |path: &str| entries().into_iter().find(|s| s.path == path).expect("the toggle");
        let (quiet, watch) = (find("/notifications/dnd_screen_share"), find("/notifications/dnd_watch_screen_share"));
        let old = mandara_config::store::parse_text("[notifications]\ndnd_screen_share = true\n").unwrap();
        for cfg in [ShellConfig::default(), old] {
            assert_eq!(super::super::get(&cfg, &quiet).as_bool(), Some(true));
            assert_eq!(super::super::get(&cfg, &watch).as_bool(), Some(false));
            let on = super::super::set(&cfg, &watch, serde_json::Value::from(true)).unwrap();
            assert!(on.notifications.dnd_watch_screen_share && on.notifications.dnd_screen_share);
            let off = super::super::set(&cfg, &quiet, serde_json::Value::from(false)).unwrap();
            assert!(!off.notifications.dnd_screen_share, "one click switches it off");
        }
    }

    #[test]
    fn alert_settings_round_trip_and_choices_are_valid() {
        let cfg = ShellConfig::default();
        for setting in entries() {
            let v = super::super::get(&cfg, &setting);
            let back = super::super::set(&cfg, &setting, v.clone())
                .unwrap_or_else(|e| panic!("{}: {e}", setting.path));
            assert_eq!(super::super::get(&back, &setting), v, "{}", setting.path);
            if let Control::Choice(choices) = &setting.control {
                for (raw, _) in choices.iter() {
                    assert!(
                        super::super::set(&cfg, &setting, super::super::choice_value(raw)).is_ok(),
                        "{} = {raw}",
                        setting.path
                    );
                }
            }
        }
    }

    /// Joined popups under a floating pill bar: the toggle is locked, but
    /// shows that joining is still saved, and a click turns it off.
    #[test]
    fn a_locked_join_shows_its_saved_value_and_turns_off() {
        let mut cfg = ShellConfig::default();
        cfg.notifications.joined = true;
        cfg.bar_mut().layout = mandara_config::BarLayout::FloatingPills;
        let setting = entries()
            .into_iter()
            .find(|s| s.path == "/notifications/joined")
            .expect("the join toggle");
        assert!(super::super::locked(&setting, &cfg).is_some());
        let on = super::super::get(&cfg, &setting).as_bool().unwrap_or(false);
        assert!(on, "the saved value, not the fallback");
        let next = super::super::locked_toggle_click(on).expect("an on toggle can be turned off");
        let off = super::super::set(&cfg, &setting, serde_json::Value::from(next)).unwrap();
        assert!(!off.notifications.joined);
        assert_eq!(
            super::super::locked_toggle_click(false),
            None,
            "turning on waits until it can apply"
        );
    }

    #[test]
    fn a_dock_on_some_displays_leaves_joining_free_for_the_others() {
        use mandara_config::alerts::ToastPosition;
        use mandara_config::outputs::{ScreenChoice, ScreenSet};
        use mandara_config::workflow::{DOCK_PLUGIN_ID, DockPosition};
        let mut cfg = ShellConfig::default();
        cfg.plugins.enabled.push(DOCK_PLUGIN_ID.into());
        cfg.dock.position = DockPosition::Bottom;
        cfg.notifications.position = ToastPosition::BottomRight;
        assert!(
            joined_locked(&cfg).is_some(),
            "the dock on every display holds every bottom edge"
        );
        cfg.displays.surfaces.dock = ScreenSet {
            show_on: ScreenChoice::Selected,
            outputs: vec!["DP-1".into()],
        };
        assert!(joined_locked(&cfg).is_none());
    }
}
