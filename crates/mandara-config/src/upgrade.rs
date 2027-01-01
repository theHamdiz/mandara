//! Upgrading configs written under older defaults.
//!
//! Mandara's rule is that a user's setup stays as they left it: changing a
//! default only affects new installs. Two tables carry the version of the
//! defaults they were written for, and a config from before that version is
//! brought forward here, on every load, before anything reads it:
//!
//! * **`[plugins] defaults_version`** — 0.1 shipped almost every built-in
//!   switched on. Since version 1 the heavier and niche ones
//!   ([`OPT_IN_SINCE_V1`]) ship switched off, and Wallhaven browsing and
//!   cursor themes became the opt-in `wallhaven` and `cursors` plugins. An
//!   older config gets each of those plugins it still had on written into
//!   `enabled`, so nothing it showed goes away: Wallhaven when
//!   `wallpaper.wallhaven` was on, cursors when any cursor setting was set.
//! * **`[integrations] version`** — 0.1 themed most external apps by
//!   default. Since version 1 every app is off until switched on. A table
//!   still exactly at the 0.1 defaults was never touched by its user, so its
//!   apps are recorded as off: nothing new is written to them, and the files
//!   Mandara wrote back then are left as they are (no surprise rewrite of
//!   the user's files on upgrade; turning an app on and off again takes its
//!   theme back). A table the user changed keeps every value. Compositor
//!   borders live in Mandara's own drop-in, so they keep their value.
//!
//! * **`[compositor] keybinds_version`** — the volume keys shipped first;
//!   the brightness keys and (version 1) the media keys came later, but a
//!   saved key list never grew, so existing installs never got them. An
//!   older list gets every hardware key it lacks (by key and modifiers);
//!   chords the user's own compositor config binds are still skipped when
//!   the drop-in is written.
//!
//! * **`[desktop.widgets] version`** — before version 1 a clock's digits
//!   were Western unless `eastern_numerals` was set, the depth clock's pill
//!   always showed Gregorian · Hijri, and widgets were set in the display
//!   face. Since then each widget has its own numerals (following its
//!   language by default), calendar and font (the widgets font by
//!   default). An older list gets explicit values that show exactly what
//!   it showed ([`crate::desktop_widgets::upgrade`]). Version 2 leaves the
//!   calendar and digits that only these defaults had set to the language;
//!   in Arabic, Persian and Urdu, where these were at home, the ones that
//!   look the same by themselves ([`crate::widget_text`]).
//! * **`[wallpaper] depth_mask`** — before 0.5 the subject mask was
//!   `auto`, `custom` (your masks only) or `off`. The depth effect is now
//!   the `wallpaper-depth` plugin with two exclusive modes (hand-tuned or
//!   model) and your own masks always win. `off` becomes
//!   `depth_effect = false` (the effect stays off); `auto` and `custom`
//!   keep the effect on in hand-tuned mode. The old key is then dropped.
//!
//! * **`[dock] pins_version`** — before version 1 the dock's launcher
//!   button sat fixed at its start (or, with `launcher_at_end`, its end),
//!   on unless `launcher_button = false`. It is now an entry of `pinned`
//!   ([`crate::dock::LAUNCHER_PIN`]) that moves like a pinned app. An older
//!   table gets the button pinned first, or after the pinned apps when it
//!   was at the end, and loses the old keys.
//!
//! * **`[bar] style_items`** — a bar style picked while keeping your items
//!   used to leave them as they were: a style with a rail showed the
//!   workspaces (and anything else the rail holds) on the rail and the bar
//!   at once, and System monitor came without its meters. A config with a
//!   style and no `settled` record gets its items fitted the way picking
//!   the style does now ([`crate::bar_styles::upgrade`]), recorded so
//!   picking another preset puts them back.
//!
//! * **`[motion] presets_version`** — the spring presets got quicker: each
//!   settled within 2 % in up to half a second, and since version 1 in
//!   about 0.3 s with the same feel. An older `[motion]` (and Studio's
//!   own, `[studio.motion]`) still exactly on a preset's earlier values
//!   takes its current ones ([`crate::motion::MotionConfig::upgrade`]),
//!   and so do the motion values an applied Look recorded
//!   ([`crate::looks::SettingUndo`]), so switching Looks still puts your
//!   own motion back. Any other tuning is yours and stays, and so do
//!   earlier values you set again once the version is recorded. An older
//!   Mandara keeps the key it doesn't know and reads the new values as
//!   custom tuning.
//!
//! * **`[looks] mirrored`** — a Look's cards always followed the reading
//!   direction, its painted clock, monitor and decoration didn't, so in
//!   Arabic, Persian and Urdu a card could cover the clock. They now move
//!   over together; the ones an older file holds as the Look placed them do
//!   so once ([`crate::looks::upgrade_direction`]).
//!
//! * **`[integrations.app_themes] sources`** — app templates used to be
//!   fetched from their upstream servers each time the catalog opened. They
//!   now ship inside Mandara, so a source exactly as older versions saved
//!   the default reads the built-in catalog of the same name instead,
//!   keeping its id, name, enabled templates and approvals. This one
//!   happens as the source is read ([`crate::app_themes::CatalogSource`]),
//!   not here, and is never written back: the file keeps the old form, so
//!   an older version still reads it. A source pinned to another commit or
//!   with any URL of its own keeps its server.
//!
//! * **`[looks] fonts_version`** — two Looks set the display font to Cairo.
//!   Mandara sets Arabic in Alexandria, and since version 1 so do they. A
//!   config that has Cairo because one of them (or a Look of yours on top
//!   of one) is applied moves to Alexandria; Cairo you picked yourself, then
//!   or later, stays.
//!
//! * **`[compositor] vrr_version`** — saving any display change used to save
//!   adaptive sync as the monitor reported it, and one that syncs only for
//!   fullscreen windows, or is set in the compositor's own config, reports
//!   off. The saved `off` then switched it off for good. An older file's
//!   `off` is dropped, so the compositor's own setting counts again; `on`
//!   and `fullscreen` stay, and so does an `off` chosen since.
//!
//! The upgrade is idempotent and runs in memory; the next write persists it.

use crate::ShellConfig;
use crate::motion::PresetValues;

/// The `[plugins]` defaults this build ships (see the module docs).
pub const PLUGIN_DEFAULTS_VERSION: u32 = 1;
/// The `[integrations]` defaults this build ships.
pub const INTEGRATIONS_VERSION: u32 = 1;
/// Since version 1 a saved adaptive sync is one someone chose.
pub const VRR_VERSION: u32 = 1;
/// The key defaults this build ships: 1 added the hardware keys, 2 Alt+V
/// for the clipboard and the Print keys for screenshots.
pub const KEYBIND_DEFAULTS_VERSION: u32 = 2;
/// The lock screen look defaults this build ships.
pub const LOCK_LOOK_VERSION: u32 = 1;
/// The dock pin defaults this build ships: 1 keeps the launcher button in
/// `pinned`.
pub const DOCK_PINS_VERSION: u32 = 1;
/// The motion presets this build ships: 1 made them quicker
/// ([`crate::motion::Preset::legacy_values`] holds the earlier ones).
pub const MOTION_PRESETS_VERSION: u32 = 1;
/// The Looks' fonts this build ships: 1 sets the two that were in Cairo
/// ([`LOOKS_ONCE_IN_CAIRO`]) in Alexandria.
pub const LOOK_FONTS_VERSION: u32 = 1;
/// The Looks whose display font was Cairo before version 1.
const LOOKS_ONCE_IN_CAIRO: [&str; 2] = ["montaza-crimson", "raml-line"];

/// Built-ins that were on by default before version 1 and ship switched off
/// since, each with the reason.
pub const OPT_IN_SINCE_V1: &[(&str, &str)] = &[
    ("app-installer", "a drop target for app packages, mostly used with the dock"),
    ("authenticator", "two-factor codes: wanted by some, kept in the keyring"),
    ("color-picker", "a designer's tool"),
    ("containers", "polls Docker and Podman"),
    ("drives", "watches mounts and removable drives"),
    ("net-speed", "samples network counters continuously"),
    ("notes", "a productivity card"),
    ("pomodoro", "a productivity card"),
    ("privacy", "keeps a monitor of microphone, camera and screen use running"),
    ("processes", "a process hunter for power users"),
    ("services", "systemd unit management for power users"),
    ("soundscapes", "an ambient sound synthesizer"),
    ("todo", "a productivity card"),
    ("updates", "checks package managers in the background"),
    ("world-clock", "a niche info card"),
];

/// The Wallhaven plugin's id (online wallpapers in the picker).
pub const WALLHAVEN_ID: &str = "wallhaven";
/// The cursor themes plugin's id (Studio → Themes → Cursor, `cursor …`).
pub const CURSORS_ID: &str = "cursors";
/// The icon themes plugin's id (Studio → Themes → Icons, `icons …`).
pub const ICONS_ID: &str = "icon-themes";
/// The sound themes plugin's id (Studio → Themes → Sounds, `sound …`).
pub const SOUND_THEMES_ID: &str = "sound-themes";

fn push_unique(list: &mut Vec<String>, id: &str) {
    if !list.iter().any(|x| x == id) {
        list.push(id.to_string());
    }
}

/// Brings `cfg` forward to the current defaults versions. Returns whether
/// anything changed.
pub fn upgrade(cfg: &mut ShellConfig) -> bool {
    let mut changed = upgrade_plugins(cfg);
    changed |= upgrade_integrations(cfg);
    changed |= upgrade_keybinds(cfg);
    changed |= upgrade_vrr(cfg);
    changed |= upgrade_lock_look(cfg);
    changed |= crate::widget_text::upgrade(cfg);
    changed |= upgrade_depth_mask(cfg);
    changed |= cfg.dock.upgrade_launcher_button();
    changed |= crate::bar_styles::upgrade(cfg);
    changed |= upgrade_motion(cfg);
    changed |= upgrade_look_id(cfg, crate::user_looks::renamed);
    changed |= upgrade_look_font(cfg, crate::user_looks::find);
    changed |= crate::looks::upgrade_direction(cfg);
    changed |= crate::bar_menu::close_empty(cfg);
    changed
}

/// Drops the `off` nobody chose (see the module docs).
fn upgrade_vrr(cfg: &mut ShellConfig) -> bool {
    use crate::outputs::VrrMode;
    if cfg.compositor.vrr_version >= VRR_VERSION {
        return false;
    }
    cfg.compositor.vrr_version = VRR_VERSION;
    let profiles = cfg.displays.profiles.iter_mut().flat_map(|profile| &mut profile.outputs);
    for output in cfg.compositor.outputs.iter_mut().chain(profiles) {
        output.vrr = output.vrr.filter(|vrr| *vrr != VrrMode::Off);
    }
    true
}

/// Follows a Look of yours that got a plain name ([`crate::user_looks::tidy_in`]):
/// the active one, and those you put away. `renamed` finds an old id's new one.
pub(crate) fn upgrade_look_id(cfg: &mut ShellConfig, renamed: impl Fn(&str) -> Option<String>) -> bool {
    let looks = &mut cfg.looks;
    let ids = std::iter::once(&mut looks.active).chain(&mut looks.hidden).filter(|id| !id.is_empty());
    let mut changed = false;
    for id in ids {
        if let Some(now) = renamed(id) {
            *id = now;
            changed = true;
        }
    }
    changed
}

/// Takes back the display font Cairo where a Look set it (see the module
/// docs); `yours` finds a Look of your own by its id.
pub(crate) fn upgrade_look_font(cfg: &mut ShellConfig, yours: impl Fn(&str) -> Option<crate::user_looks::UserLook>) -> bool {
    if cfg.looks.fonts_version >= LOOK_FONTS_VERSION {
        return false;
    }
    cfg.looks.fonts_version = LOOK_FONTS_VERSION;
    let active = cfg.looks.active.as_str();
    if active.is_empty() || cfg.typography.display_font.trim() != "Cairo" {
        return true;
    }
    let look = match crate::looks::find(active) {
        Some(look) => Some(look),
        // One of yours, unless the font is its own.
        None => yours(active).filter(|look| !look.sets("typography.display_font")).and_then(|look| look.parent()),
    };
    if let Some(look) = look.filter(|look| LOOKS_ONCE_IN_CAIRO.contains(&look.id)) {
        cfg.typography.display_font = look.display_font.into();
    }
    true
}

/// The spring fields a preset writes and a Look records.
const SPRING_KEYS: [&str; 4] = ["stiffness", "damping", "mass", "speed"];

/// Moves a `[motion]` on a preset's earlier values, and an applied Look's
/// record of them, to the preset's current values (see the module docs).
fn upgrade_motion(cfg: &mut ShellConfig) -> bool {
    let studio = cfg.studio.as_deref_mut().is_some_and(|s| s.motion.upgrade());
    let before = cfg.motion;
    if !cfg.motion.upgrade() {
        return studio;
    }
    let moved = PresetValues::of(&cfg.motion) != PresetValues::of(&before);
    upgrade_look_motion(cfg, &before, moved);
    true
}

/// The motion an applied Look set and the one it found
/// ([`crate::looks::SettingUndo`]), each moved to its preset's current
/// values when it is on a preset's earlier ones. `before` is `[motion]` as
/// read (the Look recorded only the values it changed), `moved` whether it
/// moved to a preset's current values. What the Look set moves only while
/// `[motion]` still held all of it, so it moved too: a value you changed
/// since keeps its record, and the ones you didn't are still put back.
fn upgrade_look_motion(cfg: &mut ShellConfig, before: &crate::motion::MotionConfig, moved: bool) -> bool {
    use crate::motion::MotionConfig;
    use toml::Value;
    let undo = &cfg.looks.settings;
    if !undo.iter().any(|u| u.path.starts_with("motion.")) {
        return false;
    }
    let Ok(Value::Table(base)) = Value::try_from(before) else { return false };
    // `[motion]` as read with the Look's `set` (or `was`) values over it.
    let side = |was: bool| -> Option<MotionConfig> {
        let mut t = base.clone();
        for u in undo {
            if let Some(key) = u.path.strip_prefix("motion.") {
                crate::profiles::set_path(&mut t, key, if was { u.was.clone() } else { Some(u.set.clone()) });
            }
        }
        Value::Table(t).try_into().ok()
    };
    let (Some(set), Some(mut was)) = (side(false), side(true)) else { return false };
    let set_moved = moved && set == *before;
    let set = if set_moved { cfg.motion } else { set };
    let was_moved = was.upgrade_preset().is_some();
    if !set_moved && !was_moved {
        return false;
    }
    let (Ok(set), Ok(was)) = (Value::try_from(set), Value::try_from(was)) else { return false };
    // Presets keep their choreography, so only the spring fields change:
    // record each that the Look now changes, drop those it no longer does.
    for key in SPRING_KEYS {
        let path = format!("motion.{key}");
        let (was, set) = (was.get(key).cloned(), set.get(key).cloned());
        let at = cfg.looks.settings.iter().position(|u| u.path == path);
        match (set, at) {
            (Some(set), Some(i)) if was.as_ref() != Some(&set) => cfg.looks.settings[i] = crate::looks::SettingUndo { path, was, set },
            (Some(set), None) if was.as_ref() != Some(&set) => cfg.looks.settings.push(crate::looks::SettingUndo { path, was, set }),
            (_, Some(i)) => {
                cfg.looks.settings.remove(i);
            }
            _ => {}
        }
    }
    true
}

/// The pre-0.5 subject-mask choice: `off` keeps the depth effect off.
fn upgrade_depth_mask(cfg: &mut ShellConfig) -> bool {
    let Some(old) = cfg.wallpaper.depth_mask.take() else { return false };
    if old == crate::DepthMask::Off {
        cfg.wallpaper.depth_effect = false;
    }
    true
}

/// The lock screen blurred and darkened the wallpaper beyond recognition
/// by default; a `[lock]` still at those old defaults gets the lighter
/// ones. Values the user chose stay.
fn upgrade_lock_look(cfg: &mut ShellConfig) -> bool {
    use crate::desktop::defaults::{LOCK_BLUR_PX, LOCK_BLUR_PX_V0, LOCK_DIM, LOCK_DIM_V0};
    let lock = &mut cfg.lock;
    if lock.look_version >= LOCK_LOOK_VERSION {
        return false;
    }
    if (lock.blur - LOCK_BLUR_PX_V0).abs() < 0.01 && (lock.dim - LOCK_DIM_V0).abs() < 0.001 {
        lock.blur = LOCK_BLUR_PX;
        lock.dim = LOCK_DIM;
    }
    lock.look_version = LOCK_LOOK_VERSION;
    true
}

/// Adds the hardware keys (media, brightness, volume) an older key list
/// lacks.
fn upgrade_keybinds(cfg: &mut ShellConfig) -> bool {
    let c = &mut cfg.compositor;
    if c.keybinds_version >= KEYBIND_DEFAULTS_VERSION {
        return false;
    }
    let mut new = if c.keybinds_version < 1 { crate::compositor::hardware_keybinds() } else { Vec::new() };
    new.extend(crate::compositor::added_keybinds().into_iter().filter(|(since, _)| *since > c.keybinds_version).map(|(_, bind)| bind));
    for bind in new {
        if !c.keybinds.iter().any(|b| b.chord() == bind.chord()) {
            c.keybinds.push(bind);
        }
    }
    c.keybinds_version = KEYBIND_DEFAULTS_VERSION;
    true
}

/// Keeps on what an older config had on under the old plugin defaults.
fn upgrade_plugins(cfg: &mut ShellConfig) -> bool {
    let legacy_wallhaven = cfg.wallpaper.wallhaven.take();
    if cfg.plugins.defaults_version >= PLUGIN_DEFAULTS_VERSION {
        return legacy_wallhaven.is_some();
    }
    let plugins = &mut cfg.plugins;
    let kept_on = |plugins: &crate::PluginsConfig, id: &str| !plugins.disabled.iter().any(|d| d == id) && !plugins.is_removed(id);
    for (id, _) in OPT_IN_SINCE_V1 {
        if kept_on(plugins, id) {
            push_unique(&mut plugins.enabled, id);
        }
    }
    // Wallhaven browsing was on by default.
    if legacy_wallhaven != Some(false) && kept_on(plugins, WALLHAVEN_ID) {
        push_unique(&mut plugins.enabled, WALLHAVEN_ID);
    }
    // A cursor someone picked keeps being applied.
    if cfg.compositor.input.cursor != crate::input::CursorInput::default() && kept_on(plugins, CURSORS_ID) {
        push_unique(&mut plugins.enabled, CURSORS_ID);
    }
    plugins.defaults_version = PLUGIN_DEFAULTS_VERSION;
    true
}

/// The 0.1 `[integrations]` defaults.
fn integrations_v0() -> crate::IntegrationsConfig {
    crate::IntegrationsConfig { version: 0, con: false, kvantum_apply: false, firefox: false, cava: false, tmux: false, zellij: false, spicetify: false, ..crate::IntegrationsConfig::all(true) }
}

/// Records apps that were only themed because 0.1 did so by default as off.
fn upgrade_integrations(cfg: &mut ShellConfig) -> bool {
    let i = &mut cfg.integrations;
    if i.version >= INTEGRATIONS_VERSION {
        return false;
    }
    let untouched = crate::IntegrationsConfig { version: 0, ..i.clone() } == integrations_v0();
    if untouched {
        let borders = i.compositor_borders;
        *i = crate::IntegrationsConfig { compositor_borders: borders, ..crate::IntegrationsConfig::all(false) };
    }
    i.version = INTEGRATIONS_VERSION;
    true
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn adaptive_sync_nobody_switched_off_is_the_compositors_again() {
        use crate::outputs::{DisplayProfile, OutputConfig, VrrMode};
        let output = |vrr| OutputConfig { name: "DP-1".into(), vrr, ..Default::default() };
        let old = |vrr| {
            let mut cfg = ShellConfig::default();
            cfg.compositor.vrr_version = 0;
            cfg.compositor.outputs = vec![output(vrr)];
            cfg.displays.profiles = vec![DisplayProfile::new("Desk".into(), vec![output(vrr)])];
            cfg
        };
        let after = |mut cfg: ShellConfig| {
            assert!(upgrade(&mut cfg));
            assert!(!upgrade_vrr(&mut cfg), "once");
            (cfg.compositor.outputs[0].vrr, cfg.displays.profiles[0].outputs[0].vrr)
        };
        assert_eq!(after(old(Some(VrrMode::Off))), (None, None));
        for vrr in [None, Some(VrrMode::On), Some(VrrMode::Fullscreen)] {
            assert_eq!(after(old(vrr)), (vrr, vrr));
        }
        // Chosen since: it stays.
        let mut chosen = ShellConfig::default();
        chosen.compositor.outputs = vec![output(Some(VrrMode::Off))];
        upgrade(&mut chosen);
        assert_eq!(chosen.compositor.outputs[0].vrr, Some(VrrMode::Off));
    }

    /// A `[plugins]` / `[integrations]` / `[wallpaper]` excerpt as 0.1 wrote it.
    const V0_CONFIG: &str = r#"
[wallpaper]
wallhaven = true

[integrations]
ghostty = true
gtk4 = true
qt6 = true
zed = true
fuzzel = true
btop = true
compositor_borders = true
kvantum = true
kvantum_apply = false
kitty = true
foot = true
alacritty = true
wezterm = true
helix = true
neovim = true
firefox = false
vesktop = true
kde = true

[plugins]
enabled = ["dock"]
disabled = ["notes"]
"#;

    fn load(text: &str) -> ShellConfig {
        let mut cfg: ShellConfig = toml::from_str(text).unwrap();
        upgrade(&mut cfg);
        cfg
    }

    #[test]
    fn an_old_dock_launcher_button_is_pinned_where_it_was() {
        use crate::dock::LAUNCHER_PIN;
        let mut c: ShellConfig = toml::from_str("[dock]\npinned = [\"firefox\"]\nlauncher_button = true\nlauncher_at_end = true\n").unwrap();
        assert!(upgrade(&mut c));
        assert_eq!(c.dock.pinned, ["firefox", LAUNCHER_PIN]);
        assert!(!toml::to_string(&c).unwrap().contains("launcher_button"));
        // A dock table without a pinned list keeps the default one, which
        // already has the button first.
        let mut d: ShellConfig = toml::from_str("[dock]\nlauncher_button = true\nlauncher_at_end = false\n").unwrap();
        upgrade(&mut d);
        assert_eq!(d.dock.pinned, ShellConfig::default().dock.pinned);
        assert_eq!(d.dock.pinned.iter().filter(|p| *p == LAUNCHER_PIN).count(), 1);
    }

    #[test]
    fn a_saved_config_with_upstream_template_servers_loads_the_built_in_catalogs() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("config.toml");
        std::fs::write(&path, "[integrations.app_themes]\nenabled = [\"community:bat\"]\n[[integrations.app_themes.sources]]\nid = \"community\"\nname = \"Community templates\"\nkind = \"index\"\nindex_url = \"https://api.noctalia.dev/templates\"\nfiles_url = \"https://api.noctalia.dev/templates/{app}/{file}\"\n").unwrap();
        let mut store = crate::store::ConfigStore::open(&path).unwrap();
        let themes = &store.get().integrations.app_themes;
        assert_eq!(themes.sources[0].builtin_catalog(), Some("community"));
        assert_eq!(themes.enabled, ["community:bat"]);
        // A save keeps the form an older version reads (it knows no
        // `kind = "builtin"` and would drop the whole table).
        store.update(|cfg| cfg.integrations.app_themes.run_hooks = false);
        store.flush().unwrap();
        let saved = std::fs::read_to_string(&path).unwrap();
        assert!(!saved.contains("\"builtin") && saved.contains("index_url = \"https://api.noctalia.dev/templates\""), "{saved}");
        let again = crate::store::ConfigStore::open(&path).unwrap();
        assert_eq!(again.get().integrations.app_themes.sources, store.get().integrations.app_themes.sources);
    }

    #[test]
    fn old_depth_mask_choice_carries_over() {
        let mut off: ShellConfig = toml::from_str("[wallpaper]\ndepth_mask = \"off\"\n").unwrap();
        assert!(off.wallpaper.depth_effect);
        assert!(upgrade(&mut off));
        assert!(!off.wallpaper.depth_effect, "an effect switched off stays off");
        assert_eq!(off.wallpaper.depth_mask, None, "the old key is consumed");
        assert!(!toml::to_string(&off).unwrap().contains("depth_mask"));
        for old in ["auto", "custom"] {
            let mut c: ShellConfig = toml::from_str(&format!("[wallpaper]\ndepth_mask = \"{old}\"\n")).unwrap();
            upgrade(&mut c);
            assert!(c.wallpaper.depth_effect);
            assert_eq!(c.wallpaper.depth.mode, crate::DepthMode::HandTuned);
        }
        let mut fresh = ShellConfig::default();
        assert!(!upgrade_depth_mask(&mut fresh), "nothing to do without the old key");
    }

    #[test]
    fn fresh_configs_are_current_and_upgrade_to_themselves() {
        let mut cfg = ShellConfig::default();
        assert_eq!(cfg.plugins.defaults_version, PLUGIN_DEFAULTS_VERSION);
        assert_eq!(cfg.integrations.version, INTEGRATIONS_VERSION);
        assert!(cfg.plugins.enabled.is_empty(), "nothing opt-in is on in a fresh config");
        assert!(!upgrade(&mut cfg), "a fresh config needs no upgrade");
        // And a written-then-read fresh config stays current.
        let back = load(&toml::to_string(&ShellConfig::default()).unwrap());
        assert_eq!(back, ShellConfig::default());
    }

    /// Widgets written before their numerals, calendar and font were
    /// options show what they showed: Western digits even in Arabic, the
    /// Eastern ones where asked for, the depth pill's two calendars. What
    /// the language gives by itself is left to it.
    #[test]
    fn old_widget_lists_keep_their_digits_calendars_and_faces() {
        use crate::desktop_widgets::{Calendar, FontRole, Numerals, WIDGETS_VERSION, WidgetKind};
        let old = "[general]\nlocale = \"arabic\"\n[desktop.widgets]\nmigrated = true\n\n[[desktop.widgets.items]]\nid = \"depth-clock\"\nkind = \"clock\"\nface = \"stacked\"\n[desktop.widgets.items.look]\nfont = \"display\"\n\n[[desktop.widgets.items]]\nid = \"clock-1\"\nkind = \"clock\"\nface = \"minimal\"\neastern_numerals = true\n\n[[desktop.widgets.items]]\nid = \"monitor-1\"\nkind = \"monitor\"\n[desktop.widgets.items.look]\nfont = \"mono\"\n";
        let cfg = load(old);
        let w = &cfg.desktop.widgets;
        assert_eq!(w.version, WIDGETS_VERSION);
        let WidgetKind::Clock(depth) = &w.items[0].kind else { panic!() };
        assert_eq!((depth.locale.numerals, depth.locale.calendar, depth.look.font), (Numerals::Western, Calendar::Auto, FontRole::Widgets));
        assert_eq!(depth.calendar(mandara_i18n::Lang::Ar), Calendar::Both);
        let WidgetKind::Clock(c) = &w.items[1].kind else { panic!() };
        assert_eq!((c.locale.numerals, c.locale.calendar), (Numerals::EasternArabic, Calendar::Auto));
        assert_eq!(c.calendar(mandara_i18n::Lang::Ar), Calendar::Gregorian);
        let WidgetKind::Monitor(m) = &w.items[2].kind else { panic!() };
        assert_eq!((m.locale.numerals, m.look.font), (Numerals::Western, FontRole::Mono), "a chosen face stays");
        // Only the widgets: the calendar's own `eastern_numerals` is a
        // different, current setting.
        let text = toml::to_string(&cfg.desktop.widgets).unwrap();
        assert!(!text.contains("eastern_numerals"), "the old key isn't written back");
        let mut again = cfg.clone();
        assert!(!upgrade(&mut again), "runs once");
        let english = load(&old.replace("arabic", "english"));
        let w = &english.desktop.widgets;
        assert_eq!(w.version, WIDGETS_VERSION);
        let text: Vec<_> = w.items.iter().filter_map(|w| w.kind.locale()).map(|text| (text.numerals, text.calendar)).collect();
        assert_eq!(text, [(Numerals::Auto, Calendar::Auto), (Numerals::EasternArabic, Calendar::Auto), (Numerals::Auto, Calendar::Auto)]);
        // New widgets follow the language and the widgets font.
        let fresh = crate::desktop_widgets::ClockWidget::default();
        assert_eq!((fresh.locale.numerals, fresh.look.font), (Numerals::Auto, FontRole::Widgets));
    }

    #[test]
    fn every_external_app_is_off_by_default() {
        let i = ShellConfig::default().integrations;
        assert!(!i.any_app() && !i.compositor_borders, "{i:?}");
        assert_eq!(i, crate::IntegrationsConfig::all(false));
    }

    #[test]
    fn the_old_lock_defaults_become_the_lighter_ones() {
        use crate::desktop::defaults::{LOCK_BLUR_PX, LOCK_DIM};
        let old: ShellConfig = toml::from_str("[lock]\nblur = 28.0\ndim = 0.35\n").unwrap();
        let mut cfg = old.clone();
        assert!(upgrade(&mut cfg));
        assert_eq!((cfg.lock.blur, cfg.lock.dim), (LOCK_BLUR_PX, LOCK_DIM));
        let mut chosen: ShellConfig = toml::from_str("[lock]\nblur = 40.0\ndim = 0.35\n").unwrap();
        upgrade(&mut chosen);
        assert_eq!((chosen.lock.blur, chosen.lock.dim), (40.0, 0.35), "your own values stay");
        assert!(!upgrade(&mut cfg), "runs once");
    }

    /// Issue #13: an install from before the media and brightness keys gets
    /// them added once; keys it already binds keep their action.
    #[test]
    fn older_key_lists_get_the_hardware_keys() {
        use crate::compositor::{BindAction, Keybind};
        let mut cfg = ShellConfig::default();
        let own_play = Keybind::new(&[], "XF86AudioPlay", BindAction::Mandara("media next".into()));
        cfg.compositor.keybinds = vec![Keybind::new(&["super"], "space", BindAction::Mandara("launcher toggle".into())), own_play.clone()];
        cfg.compositor.keybinds_version = 0;
        assert!(upgrade(&mut cfg));
        let keys: Vec<&str> = cfg.compositor.keybinds.iter().map(|b| b.key.as_str()).collect();
        for key in ["XF86AudioNext", "XF86AudioPrev", "XF86MonBrightnessUp", "XF86MonBrightnessDown", "XF86AudioMute", "XF86AudioRaiseVolume"] {
            assert!(keys.contains(&key), "{key} missing from {keys:?}");
        }
        assert_eq!(cfg.compositor.keybinds.iter().filter(|b| b.key == "XF86AudioPlay").collect::<Vec<_>>(), [&own_play], "your own binding stays");
        assert_eq!(cfg.compositor.keybinds_version, KEYBIND_DEFAULTS_VERSION);
        let after = cfg.compositor.keybinds.len();
        assert!(!upgrade(&mut cfg) && cfg.compositor.keybinds.len() == after, "runs once");
        // A file without the field reads as version 0.
        let old: ShellConfig = toml::from_str("[compositor]\nmanage = true\n").unwrap();
        assert_eq!(old.compositor.keybinds_version, 0);
    }

    /// Alt+V opens the clipboard on configs from before it was a default,
    /// unless Alt+V already does something else there.
    #[test]
    fn older_key_lists_get_alt_v_for_the_clipboard() {
        use crate::compositor::{BindAction, Keybind};
        let clipboard = |b: &Keybind| b.chord() == "alt+v" && b.action == BindAction::Mandara("panel toggle clipboard".into());
        let mut cfg = ShellConfig::default();
        cfg.compositor.keybinds.retain(|b| !clipboard(b));
        cfg.compositor.keybinds_version = 1;
        assert!(upgrade(&mut cfg));
        assert_eq!(cfg.compositor.keybinds.iter().filter(|b| clipboard(b)).count(), 1);
        assert!(!cfg.compositor.keybinds.iter().any(|b| b.key == "XF86AudioPlay" && b.chord() != "xf86audioplay"), "version 1 isn't given the hardware keys twice");
        let mut taken = ShellConfig::default();
        let own = Keybind::new(&["alt"], "v", BindAction::Spawn("my-clipboard".into()));
        taken.compositor.keybinds = vec![own.clone()];
        taken.compositor.keybinds_version = 1;
        upgrade(&mut taken);
        let alt_v: Vec<&Keybind> = taken.compositor.keybinds.iter().filter(|b| b.chord() == "alt+v").collect();
        assert_eq!(alt_v, [&own], "your own Alt+V stays, and no second one is added");
        assert!(taken.compositor.keybinds.iter().any(|b| b.key == "Print" && b.mods.is_empty()), "the Print keys still arrive");
    }

    #[test]
    fn old_configs_keep_the_plugins_they_had_on() {
        let cfg = load(V0_CONFIG);
        assert_eq!(cfg.plugins.defaults_version, PLUGIN_DEFAULTS_VERSION);
        for (id, _) in OPT_IN_SINCE_V1 {
            let on = cfg.plugins.opted_in(id);
            assert_eq!(on, *id != "notes", "{id}: kept on unless the user had switched it off");
        }
        assert!(cfg.plugins.opted_in("dock"), "the user's own choices stay");
        assert!(cfg.plugins.opted_in(WALLHAVEN_ID), "Wallhaven was on: the plugin is on");
        assert!(!cfg.plugins.opted_in(CURSORS_ID), "no cursor was set: cursors stay off");
        assert_eq!(cfg.wallpaper.wallhaven, None, "the old key is consumed");
        // Idempotent.
        let mut again = cfg.clone();
        assert!(!upgrade(&mut again));
        assert_eq!(again, cfg);
    }

    #[test]
    fn wallhaven_off_stays_off_and_a_chosen_cursor_turns_cursors_on() {
        let text = V0_CONFIG.replace("wallhaven = true", "wallhaven = false") + "\n[compositor.input.cursor]\ntheme = \"Bibata-Modern-Ice\"\n";
        let cfg = load(&text);
        assert!(!cfg.plugins.opted_in(WALLHAVEN_ID));
        assert!(cfg.plugins.opted_in(CURSORS_ID));
        // A removed plugin is never brought back.
        let removed = load(&V0_CONFIG.replace("disabled = [\"notes\"]", "disabled = [\"todo\"]\nremoved = [\"todo\"]"));
        assert!(!removed.plugins.opted_in("todo") && !removed.plugins.enabled.iter().any(|e| e == "todo"));
    }

    #[test]
    fn untouched_old_integrations_are_recorded_off_and_changed_ones_kept() {
        let cfg = load(V0_CONFIG);
        assert_eq!(cfg.integrations.version, INTEGRATIONS_VERSION);
        assert!(!cfg.integrations.any_app(), "on only by the old default: recorded off");
        assert!(cfg.integrations.compositor_borders, "borders live in Mandara's own drop-in and keep their value");
        // A user who changed anything chose their set: every value stays.
        let chosen = load(&V0_CONFIG.replace("kitty = true", "kitty = false"));
        assert!(chosen.integrations.gtk4 && chosen.integrations.ghostty && !chosen.integrations.kitty);
        let mut again = chosen.clone();
        assert!(!upgrade(&mut again), "idempotent");
    }

    /// `[motion]` on `p`'s values, as a release from before the presets got
    /// quicker wrote it (no `presets_version`).
    fn legacy_motion(p: crate::motion::Preset) -> crate::motion::MotionConfig {
        let v = p.legacy_values().unwrap();
        crate::motion::MotionConfig { stiffness: v.stiffness, damping: v.damping, mass: v.mass, speed: v.speed, choreography: v.choreography, presets_version: 0, ..Default::default() }
    }

    /// A config an earlier release wrote after applying `look` (whose motion
    /// preset is `preset`) over `yours`: what it recorded for `[motion]`.
    fn legacy_look(look: &str, preset: crate::motion::Preset, yours: crate::motion::MotionConfig) -> ShellConfig {
        let mut cfg = crate::looks::find(look).unwrap().apply(&ShellConfig::default(), Default::default());
        let set = legacy_motion(preset);
        cfg.motion = set;
        cfg.looks.settings.retain(|u| !u.path.starts_with("motion."));
        let (set, yours) = (crate::profiles::to_table(&ShellConfig { motion: set, ..Default::default() }).unwrap(), crate::profiles::to_table(&ShellConfig { motion: yours, ..Default::default() }).unwrap());
        let mut leaves = Vec::new();
        crate::looks::leaves(set["motion"].as_table().unwrap(), "motion", &mut leaves);
        for (path, value) in leaves {
            let was = crate::profiles::get_path(&yours, &path).cloned();
            if was.as_ref() != Some(&value) {
                cfg.looks.settings.push(crate::looks::SettingUndo { path, was, set: value });
            }
        }
        cfg
    }

    #[test]
    fn a_motion_preset_saved_before_it_got_quicker_moves_to_its_new_values() {
        use crate::motion::{MotionConfig, Preset};
        let text = "[motion]\nstiffness = 280.0\ndamping = 16.0\nmass = 1.0\nspeed = 1.0\nreduce_motion = true\n[motion.surfaces]\ndock = 0.5\n";
        let mut cfg: ShellConfig = toml::from_str(text).unwrap();
        assert!(upgrade(&mut cfg));
        assert_eq!(cfg.motion.preset(), Some(Preset::Bouncy));
        assert!(cfg.motion.reduce_motion && cfg.motion.surfaces.dock == 0.5);
        let mut again = cfg.clone();
        assert!(!upgrade(&mut again), "idempotent");
        assert_eq!(again, cfg);
        // Your own tuning stays exactly as it is.
        let mut custom: ShellConfig = toml::from_str("[motion]\nstiffness = 281.0\ndamping = 16.0\nmass = 1.0\nspeed = 1.0\n").unwrap();
        let kept = custom.motion;
        assert!(upgrade(&mut custom), "the version is recorded");
        assert_eq!(MotionConfig { presets_version: 0, ..custom.motion }, kept, "and nothing else changes");
        assert!(!upgrade(&mut custom), "once");
        assert_eq!(MotionConfig::default().preset(), Some(Preset::Default));
    }

    #[test]
    fn a_look_applied_before_the_quicker_presets_still_puts_your_motion_back() {
        use crate::motion::{MotionConfig, Preset};
        let other = crate::looks::find("pharos-ink").unwrap();
        assert_eq!(other.motion, None, "a look that leaves motion yours");
        // You were on the shipped spring and picked Cupertino (Smooth).
        let mut cfg = legacy_look("cupertino", Preset::Smooth, legacy_motion(Preset::Default));
        assert!(upgrade(&mut cfg));
        assert_eq!(cfg.motion.preset(), Some(Preset::Smooth));
        let mut again = cfg.clone();
        assert!(!upgrade(&mut again), "idempotent");
        assert_eq!(again, cfg);
        // The next look puts your motion back, on the shipped spring's new pace.
        let next = other.apply(&cfg, Default::default());
        assert_eq!(next.motion, MotionConfig::default());
        // The same look applied today records the same.
        let today = crate::looks::find("cupertino").unwrap().apply(&ShellConfig::default(), Default::default());
        assert_eq!(today.motion, cfg.motion);
        let mut a = today.looks.settings.clone();
        let mut b = cfg.looks.settings.clone();
        a.sort_by(|x, y| x.path.cmp(&y.path));
        b.sort_by(|x, y| x.path.cmp(&y.path));
        assert_eq!(a.iter().filter(|u| u.path.starts_with("motion.")).collect::<Vec<_>>(), b.iter().filter(|u| u.path.starts_with("motion.")).collect::<Vec<_>>());

        // Your own motion from before Antoniadis Garden (Felucca) comes back exactly.
        let yours = MotionConfig { stiffness: 300.0, damping: 20.0, ..MotionConfig::default() };
        let mut cfg = legacy_look("antoniadis-garden", Preset::Felucca, yours);
        assert!(upgrade(&mut cfg));
        assert_eq!(cfg.motion.preset(), Some(Preset::Felucca));
        let next = other.apply(&cfg, Default::default());
        assert_eq!(next.motion, yours);

        // A value you changed after the look stays yours; the rest goes back.
        let mut cfg = legacy_look("cupertino", Preset::Smooth, legacy_motion(Preset::Default));
        cfg.motion.damping = 30.0;
        let custom = cfg.motion;
        upgrade(&mut cfg);
        assert_eq!(MotionConfig { presets_version: 0, ..cfg.motion }, custom, "custom tuning isn't upgraded");
        let next = other.apply(&cfg, Default::default());
        assert_eq!((next.motion.stiffness, next.motion.damping, next.motion.mass), (280.0, 30.0, 1.0));
        assert_eq!(next.motion.speed, MotionConfig::default().speed, "your earlier shipped spring, at its new pace");
    }

    /// Studio's own look stored its motion too: an earlier one comes forward
    /// with `[motion]`, so the Studio Look you picked is still the one shown
    /// as picked, at the new pace.
    #[test]
    fn studios_own_motion_moves_with_the_presets() {
        use crate::motion::Preset;
        use crate::studio::StudioLook;
        for look in StudioLook::ALL {
            let mut old = look.appearance();
            old.motion = legacy_motion(Preset::Default);
            let text = toml::to_string(&ShellConfig { studio: Some(Box::new(old)), ..Default::default() }).unwrap();
            let text: String = text.lines().filter(|l| !l.starts_with("presets_version")).map(|l| format!("{l}\n")).collect();
            let cfg = load(&text);
            assert_eq!(cfg.studio.as_deref(), Some(&look.appearance()), "{look:?}");
        }
    }

    /// Once the version is recorded, the earlier values are yours like any
    /// others: the shipped spring at 1.0×, or Smooth's slower spring typed
    /// back in, stays across loads, and so does what a Look found.
    #[test]
    fn earlier_values_you_set_again_stay_yours() {
        use crate::motion::{MotionConfig, Preset};
        for p in [Preset::Default, Preset::Smooth, Preset::Felucca] {
            let cfg = ShellConfig { motion: MotionConfig { presets_version: MOTION_PRESETS_VERSION, ..legacy_motion(p) }, ..Default::default() };
            let read = load(&toml::to_string(&cfg).unwrap());
            assert_eq!(read.motion, cfg.motion, "{p:?}");
            assert!(!upgrade(&mut cfg.clone()), "{p:?}");
        }
        // A Look applied today over your 1.0× spring puts 1.0× back.
        let slow = MotionConfig { speed: 1.0, ..MotionConfig::default() };
        let cfg = crate::looks::find("cupertino").unwrap().apply(&ShellConfig { motion: slow, ..Default::default() }, Default::default());
        let read = load(&toml::to_string(&cfg).unwrap());
        assert_eq!(read.looks.settings, cfg.looks.settings);
        let back = crate::looks::find("pharos-ink").unwrap().apply(&read, Default::default());
        assert_eq!(back.motion, slow);
    }

    /// A Look that set Cairo, as the config says it was applied.
    fn on_a_cairo_look(active: &str) -> ShellConfig {
        toml::from_str(&format!("[looks]\nactive = \"{active}\"\n[typography]\ndisplay_font = \"Cairo\"\nui_font = \"Cairo\"\n")).unwrap()
    }

    #[test]
    fn a_font_only_a_look_set_moves_to_alexandria_once() {
        for look in LOOKS_ONCE_IN_CAIRO {
            assert_eq!(crate::looks::find(look).unwrap().display_font, "Alexandria", "{look}");
            let mut cfg = on_a_cairo_look(look);
            assert!(upgrade(&mut cfg));
            assert_eq!(cfg.typography.display_font, "Alexandria", "{look}");
            assert_eq!(cfg.typography.ui_font, "Cairo", "no Look set the interface font");
            // Picked afterwards, it stays.
            cfg.typography.display_font = "Cairo".into();
            let mut again: ShellConfig = toml::from_str(&toml::to_string(&cfg).unwrap()).unwrap();
            assert!(!upgrade(&mut again), "once");
            assert_eq!(again.typography.display_font, "Cairo", "{look}");
        }
    }

    #[test]
    fn a_font_you_picked_yourself_stays() {
        for look in ["", "corniche-dusk"] {
            let mut cfg = on_a_cairo_look(look);
            upgrade(&mut cfg);
            assert_eq!(cfg.typography.display_font, "Cairo", "{look:?}");
        }
        let mut other = on_a_cairo_look("raml-line");
        other.typography.display_font = "Amiri".into();
        upgrade(&mut other);
        assert_eq!(other.typography.display_font, "Amiri");
    }

    /// A Look of your own on top of one of the two takes their font along,
    /// unless it has its own.
    #[test]
    fn a_look_that_got_a_plain_name_stays_on_and_stays_hidden() {
        let now = |id: &str| (id == "mine-custom-custom").then(|| "mine-2".to_string());
        let mut cfg = ShellConfig::default();
        assert!(!upgrade_look_id(&mut cfg, now), "no look of yours is on");
        cfg.looks.active = "mine-custom-custom".into();
        cfg.looks.hidden = vec!["evening".into(), "mine-custom-custom".into()];
        assert!(upgrade_look_id(&mut cfg, now));
        assert_eq!((cfg.looks.active.as_str(), cfg.looks.hidden.as_slice()), ("mine-2", ["evening".to_string(), "mine-2".into()].as_slice()));
        assert!(!upgrade_look_id(&mut cfg, now));
    }

    #[test]
    fn a_font_your_own_look_took_from_its_parent_moves_too() {
        let child = |settings: &str| {
            let text = format!("format = 1\nid = \"mine\"\nname = \"Mine\"\nparent = \"raml-line\"\n{settings}");
            move |id: &str| (id == "mine").then(|| crate::user_looks::parse(&text).unwrap())
        };
        let mut cfg = on_a_cairo_look("mine");
        assert!(upgrade_look_font(&mut cfg, child("")));
        assert_eq!(cfg.typography.display_font, "Alexandria");
        let mut own = on_a_cairo_look("mine");
        upgrade_look_font(&mut own, child("[settings.typography]\ndisplay_font = \"Cairo\"\n"));
        assert_eq!(own.typography.display_font, "Cairo");
        let mut gone = on_a_cairo_look("mine");
        upgrade_look_font(&mut gone, |_| None);
        assert_eq!(gone.typography.display_font, "Cairo", "nobody knows who set it");
    }

    #[test]
    fn a_profile_saved_with_such_a_look_moves_too() {
        let old = on_a_cairo_look("montaza-crimson");
        let mut table = crate::profiles::to_table(&old).unwrap();
        crate::profiles::set_path(&mut table, "looks.fonts_version", None);
        let profile = crate::profiles::Profile { name: "Old".into(), description: String::new(), scope: Default::default(), saved: String::new(), paths: Vec::new(), config: table };
        let next = crate::profiles::apply(&ShellConfig::default(), &profile).unwrap();
        assert_eq!(next.typography.display_font, "Alexandria");
    }

    /// Arabic is set in Alexandria: no default, Look or preset names Cairo.
    #[test]
    fn nothing_mandara_ships_is_set_in_cairo() {
        let shipped = toml::to_string(&ShellConfig::default()).unwrap();
        assert!(!shipped.contains("\"Cairo\""), "{shipped}");
        for look in crate::looks::LOOKS {
            let set = toml::to_string(&look.apply(&ShellConfig::default(), crate::looks::LookOptions::default())).unwrap();
            assert!(!set.contains("\"Cairo\""), "{}", look.id);
        }
    }
}
