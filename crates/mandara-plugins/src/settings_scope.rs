//! The `settings:<pointer>` capability: which of the person's settings a
//! plugin may read and change once they grant it, and how a change is
//! applied.
//!
//! A plugin names a JSON pointer prefix into the config (`settings:/style`,
//! `settings:/bar/height`); the person grants it in Studio. What the grant
//! can reach is the intersection of that prefix and a vetted allow-list of
//! appearance settings ([`PRESENTATION`]), and nothing in it may name a
//! program, a command, a file, a folder, a web address, a plugin, a grant,
//! a shortcut or a security setting ([`DENIED_WORDS`], string values that
//! look like paths or addresses). No grant can widen either list: the
//! shell checks both again on every request, against the live config.
//!
//! `/bar/…` names the same key on every bar (the config keeps bars at
//! `/bars/<id>/…`; the shell resolves `/bar/…` to the primary bar, like
//! `mandara msg config set` does).

use mandara_config::ShellConfig;
use serde_json::Value;

/// Settings permissions one plugin may declare.
pub const MAX_SCOPES: usize = 16;
/// Longest pointer, deepest pointer and longest segment a request may name.
pub const MAX_POINTER_BYTES: usize = 256;
pub const MAX_POINTER_DEPTH: usize = 8;
const MAX_SEGMENT_BYTES: usize = 64;
/// Longest text a plugin may write into one setting, and the size of the
/// value it may write at once (objects and lists count every item).
pub const MAX_TEXT_BYTES: usize = 256;
pub const MAX_VALUE_ITEMS: usize = 512;
const MAX_VALUE_DEPTH: usize = 8;

/// Where a `settings:` grant can ever reach: appearance only, as canonical
/// config pointers (`*` is any bar's id). A request must be at or inside
/// one of these. Behaviour, data and anything that runs or opens
/// something stays out: bar contents and click actions, the dock's apps,
/// the launcher's commands and providers, wallpaper folders and slideshow,
/// the lock screen, the greeter, notifications rules, hooks, startup apps,
/// shortcuts, the compositor, plugins, updates, network, power, privacy
/// and every account or credential setting.
pub const PRESENTATION: &[&str] = &[
    "/theme/mode",
    "/theme/source",
    "/theme/adjustments",
    "/theme/transition_ms",
    "/theme/auto",
    "/theme/light_at",
    "/theme/dark_at",
    "/style",
    "/appearance/bar_icons",
    "/appearance/launcher_icons",
    "/appearance/app_icon_shape",
    "/typography/ui_font",
    "/typography/display_font",
    "/typography/arabic_font",
    "/typography/mono_font",
    "/typography/bar_font",
    "/typography/panels_font",
    "/typography/studio_font",
    "/typography/widgets_font",
    "/typography/scale",
    "/typography/weight",
    "/motion",
    "/grain",
    "/panels",
    "/bars/*/layout",
    "/bars/*/position",
    "/bars/*/height",
    "/bars/*/edge_gap",
    "/bars/*/side_gap",
    "/bars/*/corner_radius",
    "/bars/*/flare_radius",
    "/bars/*/panel_radius",
    "/bars/*/opacity",
    "/bars/*/chip_padding",
    "/bars/*/chip_spacing",
    "/bars/*/tint",
    "/bars/*/rim_width",
    "/bars/*/rim_intensity",
    "/bars/*/shadow_strength",
    "/bars/*/text_scale",
    "/bars/*/icon_scale",
    "/bars/*/center_align",
    "/bars/*/separator",
    "/bars/*/compact_height",
    "/bars/*/notch_width",
    "/bars/*/accent_line",
    "/bars/*/vertical_width",
    "/bars/*/frame_thickness",
    "/bars/*/hover_highlight",
    "/bars/*/font_weight",
    "/bars/*/capsule_fill",
    "/bars/*/capsule_strength",
    "/bars/*/window_gap",
    "/bars/*/item_shape",
    "/bars/*/icon_shape",
    "/bars/*/icon_fill",
    "/bars/*/item_inset",
    "/bars/*/auto_hide",
    "/side_bars/align",
    "/side_bars/chip_fill",
    "/side_bars/chip_padding",
    "/side_bars/chip_size",
    "/side_bars/chip_spacing",
    "/side_bars/corner_radius",
    "/side_bars/edge_gap",
    "/side_bars/flare_radius",
    "/side_bars/icon_shape",
    "/side_bars/joined",
    "/side_bars/opacity",
    "/side_bars/rim",
    "/side_bars/rim_intensity",
    "/side_bars/shadow",
    "/side_bars/shape",
    "/side_bars/tint",
    "/side_bars/width",
    "/sidebar/look",
    "/sidebar/width",
    "/wallpaper/fill",
    "/wallpaper/fill_color",
    "/wallpaper/transition",
    "/wallpaper/transition_origin",
    "/wallpaper/crossfade_ms",
    "/wallpaper/depth_effect",
    "/wallpaper/depth",
    "/wallpaper/clock_x",
    "/wallpaper/clock_y",
    "/wallpaper/clock_scale",
    "/wallpaper/desktop_clock",
    "/wallpaper/clock_style",
    "/wallpaper/show_date",
    "/wallpaper/show_weather",
    "/wallpaper/audio_ring",
    "/wallpaper/sketch",
    "/wallpaper/picker_style",
    "/wallpaper/picker_size",
    "/wallpaper/picker_focus",
    "/wallpaper/picker_names",
    "/desktop/menu/style",
    "/desktop/menu/radius",
    "/desktop/menu/item_size",
    "/desktop/menu/labels",
    "/desktop/menu/opacity",
    "/desktop/menu/animation",
    "/desktop/menu/speed",
    "/desktop/widgets/hidden",
    "/dock/alignment",
    "/dock/auto_squircle",
    "/dock/fan_items",
    "/dock/gloss",
    "/dock/grain",
    "/dock/hover_lift",
    "/dock/icon_size",
    "/dock/inactive_opacity",
    "/dock/indicator",
    "/dock/magnification",
    "/dock/magnify",
    "/dock/magnify_spread",
    "/dock/margin",
    "/dock/material",
    "/dock/motion",
    "/dock/opacity",
    "/dock/padding",
    "/dock/position",
    "/dock/radius",
    "/dock/refraction",
    "/dock/rim",
    "/dock/separator_style",
    "/dock/shadow",
    "/dock/spacing",
    "/dock/spring_feel",
    "/dock/tint",
    "/dock/tooltip_style",
    "/launcher/look",
    "/notifications/position",
    "/notifications/width",
    "/notifications/scale",
    "/notifications/opacity",
    "/notifications/show_app_name",
    "/notifications/progress_bar",
    "/osd/offset_x",
    "/osd/offset_y",
    "/osd/opacity",
    "/osd/scale",
    "/osd/show_value",
    "/screen_corners",
    "/switcher/style",
    "/switcher/thumbnail_width",
    "/switcher/captions",
    "/switcher/show_count",
    "/switcher/max_columns",
    "/switcher/previews",
    "/session_menu/style",
    "/session_menu/cards_layout",
    "/session_menu/grid_columns",
    "/visualizers",
];

/// Top-level settings no `settings:` permission may name, even as a prefix:
/// plugins and their grants, hooks, startup and default apps, the
/// compositor, the greeter and lock screen, updates, network, power,
/// privacy, integrations and accounts. (The allow-list leaves them out
/// too; this makes a manifest that asks for them fail with a clear reason.)
const DENIED_ROOTS: &[&str] = &[
    "plugins", "hooks", "apps", "compositor", "lock", "general", "updates", "network", "bluetooth", "power", "idle", "session_menu/entries", "privacy", "integrations", "displays", "clipboard", "location", "calendar", "weather", "screen_time", "edges", "hot_corners",
    "launcher/commands", "launcher/skills", "launcher/providers", "launcher/agent", "launcher/launch", "studio", "looks",
];

/// Words that put a setting out of reach wherever they appear, as a whole
/// word of a key (`middle_click/command`, `slideshow_directory`,
/// `keybinds`) in a request or in a value written: anything that names or
/// runs a program, a command, a hook or a script, an address, a file or a
/// folder, a plugin or a grant, a shortcut, a rule, an include line, an
/// update, the network or a credential.
pub const DENIED_WORDS: &[&str] = &[
    "command", "cmd", "exec", "program", "script", "hook", "url", "uri", "host", "path", "dir", "directory", "file", "folder", "plugin", "grant", "removed", "startup", "autostart", "keybind", "shortcut", "bind", "rule", "include", "raw", "skill",
    "password", "passwd", "secret", "token", "credential", "key", "keyring", "agent", "polkit", "update", "network", "proxy", "ssid", "vpn", "image", "terminal", "browser", "socket", "env", "sudo",
];

/// Whether `word` (one `_`/`-` separated part of a key, any case) is denied.
fn denied_word(word: &str) -> bool {
    let word = word.to_ascii_lowercase();
    let single = word.strip_suffix('s').unwrap_or(&word);
    DENIED_WORDS.iter().any(|w| *w == word || *w == single)
}

/// Whether a config key names something no grant may reach.
pub fn denied_key(key: &str) -> bool {
    key.split(['_', '-']).any(denied_word)
}

/// A pointer's segments, `bar` spelled out as `bars/*` (every bar).
fn segments(pointer: &str) -> Result<Vec<&str>, String> {
    if pointer.len() > MAX_POINTER_BYTES {
        return Err(format!("the setting path is longer than {MAX_POINTER_BYTES} bytes"));
    }
    let rest = pointer.strip_prefix('/').ok_or_else(|| format!("`{pointer}` must start with / (such as /bar/height)"))?;
    let mut out: Vec<&str> = Vec::new();
    for (at, seg) in rest.split('/').enumerate() {
        if seg.is_empty() || seg.len() > MAX_SEGMENT_BYTES || !seg.chars().all(|c| c.is_ascii_alphanumeric() || c == '_' || c == '-') {
            return Err(format!("`{pointer}` isn't a setting path (letters, digits, _ and - between slashes)"));
        }
        if at == 0 && seg == "bar" {
            out.extend(["bars", "*"]);
        } else {
            out.push(seg);
        }
    }
    if out.len() > MAX_POINTER_DEPTH + 1 {
        return Err(format!("`{pointer}` is deeper than {MAX_POINTER_DEPTH} levels"));
    }
    Ok(out)
}

/// Segment-wise prefix, `*` matching any one segment on either side.
fn starts_with(path: &[&str], prefix: &[&str]) -> bool {
    prefix.len() <= path.len() && prefix.iter().zip(path).all(|(a, b)| a == b || *a == "*" || *b == "*")
}

fn pattern(p: &str) -> Vec<&str> {
    p.trim_start_matches('/').split('/').collect()
}

/// Why `pointer` is out of every grant's reach, if it is: outside the
/// allow-list, under a denied root, or naming a denied word.
pub fn unreachable(pointer: &str) -> Option<String> {
    let segs = match segments(pointer) {
        Ok(segs) => segs,
        Err(e) => return Some(e),
    };
    if let Some(word) = segs.iter().find(|s| **s != "*" && denied_key(s)) {
        return Some(format!("`{pointer}` names {word}: plugins can never change programs, commands, files, addresses, plugins, shortcuts or security settings"));
    }
    if DENIED_ROOTS.iter().any(|root| starts_with(&segs, &pattern(root))) {
        return Some(format!("`{pointer}` is outside what plugins may change (appearance settings only)"));
    }
    if !PRESENTATION.iter().any(|allowed| starts_with(&segs, &pattern(allowed))) {
        return Some(format!("`{pointer}` isn't an appearance setting plugins may change"));
    }
    None
}

/// Checks a declared scope (`settings:<pointer>` in plugin.toml): a valid
/// pointer with at least one segment, not denied, and reaching at least
/// one allowed setting (it may be a parent of several, like `/wallpaper`).
pub fn valid_scope(pointer: &str) -> Result<(), String> {
    let segs = segments(pointer)?;
    if let Some(word) = segs.iter().find(|s| **s != "*" && denied_key(s)) {
        return Err(format!("`settings:{pointer}` names {word}, which plugins can never change"));
    }
    if DENIED_ROOTS.iter().any(|root| starts_with(&segs, &pattern(root))) {
        return Err(format!("`settings:{pointer}` is outside what plugins may change (appearance settings only)"));
    }
    let reaches = PRESENTATION.iter().any(|allowed| {
        let allowed = pattern(allowed);
        starts_with(&segs, &allowed) || starts_with(&allowed, &segs)
    });
    if !reaches {
        return Err(format!("`settings:{pointer}` reaches no appearance setting (see PLUGINS.md → Capabilities)"));
    }
    Ok(())
}

/// Whether `pointer` is at or inside the declared `scope`.
pub fn within(scope: &str, pointer: &str) -> bool {
    match (segments(scope), segments(pointer)) {
        (Ok(scope), Ok(pointer)) => starts_with(&pointer, &scope),
        _ => false,
    }
}

/// Every rule for one request: `pointer` is inside `scope` and reachable.
pub fn authorize(scope: &str, pointer: &str) -> Result<(), String> {
    if let Some(why) = unreachable(pointer) {
        return Err(why);
    }
    if !within(scope, pointer) {
        return Err(format!("`{pointer}` is outside `settings:{scope}`"));
    }
    Ok(())
}

/// Checks a value a plugin writes, or one it would read: bounded in size
/// and depth, no denied key anywhere inside, and no text that looks like a
/// path, a web address or a command line (a slash, a backslash, `://` or a
/// control character).
pub fn check_value(value: &Value) -> Result<(), String> {
    let mut items = 0usize;
    check_inner(value, 0, &mut items)
}

fn check_inner(value: &Value, depth: usize, items: &mut usize) -> Result<(), String> {
    *items += 1;
    if *items > MAX_VALUE_ITEMS || depth > MAX_VALUE_DEPTH {
        return Err(format!("the value is too large (at most {MAX_VALUE_ITEMS} items, {MAX_VALUE_DEPTH} levels)"));
    }
    match value {
        Value::String(s) => {
            if s.len() > MAX_TEXT_BYTES {
                return Err(format!("text in settings is at most {MAX_TEXT_BYTES} bytes"));
            }
            if s.contains(['/', '\\']) || s.contains("://") || s.chars().any(char::is_control) || s.starts_with('~') {
                return Err("plugins can't put paths, web addresses or commands into settings".into());
            }
            Ok(())
        }
        Value::Array(list) => list.iter().try_for_each(|v| check_inner(v, depth + 1, items)),
        Value::Object(map) => map.iter().try_for_each(|(k, v)| {
            if denied_key(k) {
                return Err(format!("`{k}` can't be set by plugins"));
            }
            check_inner(v, depth + 1, items)
        }),
        Value::Null | Value::Bool(_) | Value::Number(_) => Ok(()),
    }
}

/// `pointer` with `/bar/…` resolved to the primary bar (`/bars/<id>/…`),
/// the way `mandara msg config set` resolves it.
pub fn resolve(cfg: &ShellConfig, pointer: &str) -> String {
    match pointer.strip_prefix("/bar/") {
        Some(rest) => format!("/bars/{}/{rest}", cfg.bars.primary_id().unwrap_or(mandara_config::bars::PRIMARY_ID)),
        None => pointer.to_string(),
    }
}

/// Serializes and parses one top-level section of the config (only the
/// ones [`PRESENTATION`] reaches, so a request never serializes the rest).
macro_rules! sections {
    ($($field:ident),* $(,)?) => {
        /// The sections [`read`] and [`write`] handle.
        pub const SECTIONS: &[&str] = &[$(stringify!($field)),*];

        fn read_section(cfg: &ShellConfig, name: &str) -> Result<Value, String> {
            match name {
                $(stringify!($field) => serde_json::to_value(&cfg.$field).map_err(|e| e.to_string()),)*
                _ => Err(format!("`{name}` isn't a section plugins may reach")),
            }
        }

        fn write_section(cfg: &mut ShellConfig, name: &str, value: Value) -> Result<(), String> {
            match name {
                $(stringify!($field) => {
                    cfg.$field = serde_json::from_value(value).map_err(|e| format!("invalid value: {e}"))?;
                    Ok(())
                })*
                _ => Err(format!("`{name}` isn't a section plugins may reach")),
            }
        }
    };
}

sections!(theme, style, appearance, typography, motion, grain, panels, bars, side_bars, sidebar, wallpaper, desktop, dock, launcher, notifications, osd, screen_corners, switcher, session_menu, visualizers);

/// The section and the pointer inside it, for a resolved, reachable pointer.
fn split(pointer: &str) -> Result<(&str, &str), String> {
    if let Some(why) = unreachable(pointer) {
        return Err(why);
    }
    let rest = &pointer[1..];
    Ok(match rest.find('/') {
        Some(at) => (&rest[..at], &rest[at..]),
        None => (rest, ""),
    })
}

/// The value at `pointer` (resolved and reachable), if it carries nothing
/// a plugin may not see.
pub fn read(cfg: &ShellConfig, pointer: &str) -> Result<Value, String> {
    let resolved = resolve(cfg, pointer);
    let (section, inner) = split(&resolved)?;
    let tree = read_section(cfg, section)?;
    let value = tree.pointer(inner).cloned().ok_or_else(|| format!("no setting at {pointer}"))?;
    check_value(&value).map_err(|_| format!("{pointer} holds something plugins can't read"))?;
    Ok(value)
}

/// Writes `value` at `pointer` (resolved and reachable) the way `config
/// set` does: into the serialized section, which must already have that
/// key, then parsed back, so a value of the wrong type is an error and
/// nothing changes.
pub fn write(cfg: &mut ShellConfig, pointer: &str, value: Value) -> Result<(), String> {
    check_value(&value)?;
    let resolved = resolve(cfg, pointer);
    let (section, inner) = split(&resolved)?;
    let mut tree = read_section(cfg, section)?;
    let slot = if inner.is_empty() { Some(&mut tree) } else { tree.pointer_mut(inner) };
    *slot.ok_or_else(|| format!("no setting at {pointer}"))? = value;
    write_section(cfg, section, tree)?;
    if section == "bars" {
        cfg.bars.sanitize();
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn scopes_must_reach_appearance_and_nothing_else() {
        for ok in ["/style", "/bar/height", "/bars/main/height", "/wallpaper", "/theme", "/theme/mode", "/dock", "/desktop", "/typography/ui_font", "/launcher/look/width"] {
            assert!(valid_scope(ok).is_ok(), "{ok}: {:?}", valid_scope(ok));
        }
        for bad in [
            "/", "", "style", "/plugins", "/plugins/grants", "/plugins/enabled", "/hooks", "/apps/terminal", "/compositor/keybinds", "/compositor", "/launcher/commands", "/launcher/skills", "/launcher/providers", "/wallpaper/directory", "/wallpaper/slideshow/directory", "/bars/main/middle_click/command",
            "/bar/middle_click", "/general", "/lock", "/updates", "/network", "/power", "/integrations", "/session_menu/entries", "/clipboard", "/calendar", "/weather", "/location", "/privacy", "/a/../b", "/style/../plugins", "/STYLE~1x", "/x",
        ] {
            assert!(valid_scope(bad).is_err(), "{bad} must be refused");
        }
    }

    #[test]
    fn requests_stay_inside_their_scope_and_the_allow_list() {
        assert!(authorize("/style", "/style/radius_scale").is_ok());
        assert!(authorize("/bar/height", "/bar/height").is_ok());
        assert!(authorize("/bar/height", "/bars/second/height").is_ok(), "/bar/… is that key on every bar");
        assert!(authorize("/bars/main/height", "/bars/second/height").is_err());
        assert!(authorize("/bars/main", "/bars/main/middle_click/command").is_err(), "a denied word inside the scope");
        assert!(authorize("/bars/main", "/bars/main/left").is_err(), "the bar's contents aren't appearance");
        assert!(authorize("/style", "/theme/mode").is_err(), "outside the declared scope");
        assert!(authorize("/wallpaper", "/wallpaper/directory").is_err());
        assert!(authorize("/wallpaper", "/wallpaper").is_err(), "a parent of allowed keys isn't itself writable");
        assert!(authorize("/wallpaper", "/wallpaper/clock_x").is_ok());
    }

    #[test]
    fn values_never_carry_paths_commands_or_addresses() {
        for ok in [serde_json::json!(30), serde_json::json!("dark"), serde_json::json!({"kind": "preset", "preset": "catppuccin-mocha"}), serde_json::json!("#1e1e2e"), serde_json::json!("07:30")] {
            assert!(check_value(&ok).is_ok(), "{ok}");
        }
        for bad in [
            serde_json::json!("/etc/passwd"),
            serde_json::json!("~/x"),
            serde_json::json!("https://evil.example"),
            serde_json::json!("a\\b"),
            serde_json::json!("line\nbreak"),
            serde_json::json!({"kind": "wallpaper", "path": "x.png"}),
            serde_json::json!({"command": "rm"}),
            serde_json::json!("x".repeat(MAX_TEXT_BYTES + 1)),
            serde_json::Value::Array(vec![serde_json::json!(1); MAX_VALUE_ITEMS + 1]),
        ] {
            assert!(check_value(&bad).is_err(), "{bad}");
        }
    }

    /// The host's own enforcement, on a real config: a type error changes
    /// nothing, a valid value lands, and nothing outside the allow-list or
    /// carrying a path is read or written whatever the scope says.
    #[test]
    fn writes_are_type_checked_and_bounded_like_config_set() {
        let mut cfg = ShellConfig::default();
        write(&mut cfg, "/bar/height", serde_json::json!(36.0)).unwrap();
        assert_eq!(cfg.bars.primary().unwrap().height, 36.0);
        assert_eq!(read(&cfg, "/bar/height").unwrap(), serde_json::json!(36.0));
        let before = cfg.clone();
        assert!(write(&mut cfg, "/bar/height", serde_json::json!("tall")).unwrap_err().contains("invalid"));
        assert!(write(&mut cfg, "/style/nonexistent", serde_json::json!(1)).unwrap_err().contains("no setting"));
        assert!(write(&mut cfg, "/wallpaper/directory", serde_json::json!("x")).is_err());
        assert!(write(&mut cfg, "/theme/source", serde_json::json!({"kind": "wallpaper", "path": "/etc/shadow", "variant": "tonal-spot"})).is_err());
        assert!(write(&mut cfg, "/plugins/grants", serde_json::json!({})).is_err());
        assert_eq!(cfg, before, "refused writes change nothing");
        write(&mut cfg, "/theme/mode", serde_json::json!("light")).unwrap();
        assert!(!cfg.theme.mode.is_dark());
        write(&mut cfg, "/style/radius_scale", serde_json::json!(1.25)).unwrap();
        assert_eq!(cfg.style.radius_scale, 1.25);
        cfg.theme.source = mandara_theme::ThemeSource::Wallpaper { path: "/home/someone/w.jpg".into(), variant: Default::default(), seed: 0 };
        assert!(read(&cfg, "/theme/source").is_err(), "a theme made from a wallpaper names its file: not readable");
        assert!(read(&cfg, "/theme/source/kind").is_ok());
    }

    #[test]
    fn every_reachable_section_round_trips() {
        let cfg = ShellConfig::default();
        for name in SECTIONS {
            let mut copy = cfg.clone();
            let tree = read_section(&cfg, name).unwrap();
            write_section(&mut copy, name, tree).unwrap();
            assert_eq!(copy, cfg, "{name} round-trips");
        }
        // Every allowed setting can be read whole and written back as it
        // is: none holds a denied key or a path inside it.
        for allowed in PRESENTATION {
            let top = pattern(allowed)[0];
            assert!(SECTIONS.contains(&top), "{allowed}: section {top} is handled");
            let concrete = allowed.replace('*', mandara_config::bars::PRIMARY_ID);
            assert!(unreachable(&concrete).is_none(), "{allowed} passes every rule: {:?}", unreachable(&concrete));
            let value = read(&cfg, &concrete).unwrap_or_else(|e| panic!("{allowed}: {e}"));
            let mut copy = cfg.clone();
            write(&mut copy, &concrete, value).unwrap_or_else(|e| panic!("{allowed}: {e}"));
            assert_eq!(copy, cfg, "{allowed} round-trips");
        }
    }

    /// Walks the whole default config (plus the optional settings that hold
    /// files) and checks that no text naming a path, a command or an
    /// address can be reached: the allow-list leaves it out on its own,
    /// except `/theme/source`, which the value check guards.
    #[test]
    fn no_path_command_or_address_is_reachable() {
        let mut cfg = ShellConfig::default();
        cfg.wallpaper.path = Some("/home/someone/w.jpg".into());
        cfg.lock.image = Some("/home/someone/lock.jpg".into());
        cfg.appearance.launcher_icon = "/home/someone/logo.png".into();
        cfg.theme.source = mandara_theme::ThemeSource::Wallpaper { path: "/home/someone/w.jpg".into(), variant: Default::default(), seed: 0 };
        let tree = serde_json::to_value(&cfg).unwrap();
        let mut leaves = Vec::new();
        walk(&tree, String::new(), &mut leaves);
        assert!(leaves.len() > 500, "the walk sees the whole config");
        let suspicious: Vec<&(String, String)> = leaves
            .iter()
            .filter(|(pointer, value)| {
                let key_says = pointer.split('/').any(|k| k.split(['_', '-']).any(|w| ["command", "cmd", "exec", "path", "dir", "directory", "file", "folder", "url", "uri", "host", "script", "image", "terminal", "browser"].contains(&w)));
                key_says || value.starts_with('/') || value.starts_with('~') || value.contains("://")
            })
            .collect();
        assert!(suspicious.iter().any(|(p, _)| p.ends_with("/middle_click/command")) && suspicious.iter().any(|(p, _)| p == "/wallpaper/directory"), "the walk finds known ones: {suspicious:?}");
        for (pointer, value) in suspicious {
            let by_list = PRESENTATION.iter().any(|allowed| segments(pointer).is_ok_and(|segs| starts_with(&segs, &pattern(allowed))));
            if !pointer.starts_with("/theme/source/") {
                assert!(!by_list, "{pointer} = {value:?} is inside the allow-list");
            }
            assert!(unreachable(pointer).is_some() || read(&cfg, pointer).is_err(), "{pointer} = {value:?} is reachable");
        }
        assert!(read(&cfg, "/theme/source").is_err());
    }

    fn walk(value: &Value, at: String, out: &mut Vec<(String, String)>) {
        match value {
            Value::Object(map) => map.iter().for_each(|(k, v)| walk(v, format!("{at}/{k}"), out)),
            Value::Array(list) => list.iter().enumerate().for_each(|(i, v)| walk(v, format!("{at}/{i}"), out)),
            Value::String(s) => out.push((at, s.clone())),
            other => out.push((at, other.to_string())),
        }
    }
}
