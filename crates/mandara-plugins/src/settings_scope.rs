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
//! look like paths or addresses), nor a look-alike setting that starts
//! something, captures, goes online, reads your data or undoes an
//! accessibility choice ([`SIDE_EFFECTS`]). No grant can widen these
//! lists: the shell checks them again on every request, against the live
//! config, and every number against the range Studio offers for that
//! setting ([`register_number_ranges`]).
//!
//! `/bar/…` names the same key on every bar: a change goes to all of them
//! at once (all or none), and reading it reads the primary bar's. The
//! config keeps bars at `/bars/<id>/…`; a scope or pointer naming one bar
//! there reaches that bar only.

use std::sync::OnceLock;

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
/// Settings one `set` may change together (`changes`), applied all or none.
pub const MAX_BATCH: usize = 16;
/// The least opacity a plugin may give any surface (Studio may go lower):
/// notifications, panels, OSDs and the rest always stay visible.
pub const MIN_PLUGIN_OPACITY: f64 = 0.3;

/// Where a `settings:` grant can ever reach: appearance only, as canonical
/// config pointers (`*` is any bar's id). A request must be at or inside
/// one of these. Behaviour, data and anything that runs or opens
/// something stays out: bar contents and click actions, the dock's apps,
/// the launcher's commands and providers, wallpaper folders and slideshow,
/// the lock screen, the greeter, notifications rules, hooks, startup apps,
/// shortcuts, the compositor, plugins, updates, network, power, privacy
/// and every account or credential setting. Where a section mixes looks
/// with behaviour (`/launcher/look`, `/panels`, `/motion`, `/wallpaper`),
/// its appearance keys are listed one by one, so a key added there later
/// stays out until it is vetted here. Every number here has a rule in
/// Studio (a test there checks it); grain's seeds have none and stay out.
pub const PRESENTATION: &[&str] = &[
    "/theme/mode",
    "/theme/source",
    "/theme/adjustments/chroma_scale",
    "/theme/adjustments/lightness_shift",
    "/theme/adjustments/hue_shift",
    "/theme/adjustments/glass_opacity",
    "/theme/adjustments/rim_intensity",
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
    "/typography/fallback_fonts",
    "/typography/bar_font",
    "/typography/panels_font",
    "/typography/studio_font",
    "/typography/widgets_font",
    "/typography/scale",
    "/typography/weight",
    "/motion/stiffness",
    "/motion/damping",
    "/motion/mass",
    "/motion/speed",
    "/motion/intensity",
    "/motion/surfaces",
    "/motion/choreography",
    "/motion/preset_desktop",
    "/grain/*/style",
    "/grain/*/amount",
    "/grain/*/scale",
    "/grain/*/contrast",
    "/grain/*/tint",
    "/panels/width_scale",
    "/panels/max_height",
    "/panels/padding",
    "/panels/gap",
    "/panels/anchor",
    "/panels/opacity",
    "/panels/shadow_strength",
    "/panels/animation",
    "/panels/spring",
    "/panels/menu_translucent",
    "/panels/menu_opacity",
    "/panels/menu_rail",
    "/panels/menu_rail_height",
    "/panels/menu_patterns",
    "/panels/menu_calligraphy",
    "/panels/menu_tile_surface",
    "/panels/menu_tile_shadow",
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
    "/wallpaper/depth/split",
    "/wallpaper/depth/auto_split",
    "/wallpaper/clock_x",
    "/wallpaper/clock_y",
    "/wallpaper/clock_scale",
    "/wallpaper/desktop_clock",
    "/wallpaper/clock_style",
    "/wallpaper/show_date",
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
    "/dock/border_width",
    "/dock/border_color",
    "/dock/border_custom",
    "/dock/border_opacity",
    "/dock/fan_items",
    "/dock/gloss",
    "/dock/grain/style",
    "/dock/grain/amount",
    "/dock/grain/scale",
    "/dock/grain/contrast",
    "/dock/grain/tint",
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
    "/launcher/look/width",
    "/launcher/look/height",
    "/launcher/look/center_width",
    "/launcher/look/center_height",
    "/launcher/look/position",
    "/launcher/look/align_to_button",
    "/launcher/look/search_position",
    "/launcher/look/style",
    "/launcher/look/layout",
    "/launcher/look/grid_columns",
    "/launcher/look/grid_icon_size",
    "/launcher/look/grid_categories",
    "/launcher/look/grid_page",
    "/launcher/look/group_results",
    "/launcher/look/hints",
    "/launcher/look/beacon_width",
    "/launcher/look/beacon_top",
    "/launcher/look/compact",
    "/launcher/look/dim",
    "/launcher/look/app_actions",
    "/notifications/position",
    "/notifications/width",
    "/notifications/scale",
    "/notifications/opacity",
    "/notifications/progress_bar",
    "/osd/offset_x",
    "/osd/offset_y",
    "/osd/opacity",
    "/osd/scale",
    "/osd/show_value",
    "/screen_corners",
    // The screens' warmth: on or off, when, and how warm. Its place, the
    // apps that pause it and its gamma stay out.
    "/night_light/enabled",
    "/night_light/schedule",
    "/night_light/night_temperature",
    "/switcher/style",
    "/switcher/thumbnail_width",
    "/switcher/captions",
    "/switcher/show_count",
    "/switcher/max_columns",
    "/session_menu/style",
    "/session_menu/cards_layout",
    "/session_menu/grid_columns",
];

/// Settings that look like appearance but do something else, refused
/// wherever they sit (a parent on the allow-list never reaches them), each
/// with the reason. Changing one would start a download or a program,
/// capture the screen, a window or sound, go online, keep or read your
/// data, change how input reaches the shell, hide who sent something, or
/// undo an accessibility choice you made.
pub const SIDE_EFFECTS: &[(&str, &str)] = &[
    ("/wallpaper/depth/mode", "the model mode downloads a depth model and runs it on your wallpaper"),
    ("/wallpaper/depth_effect", "turning it on with the model mode starts the model download and inference"),
    ("/wallpaper/show_weather", "fetches the weather over the network for your location"),
    ("/wallpaper/audio_ring", "listens to the sound playing"),
    ("/wallpaper/match_colors", "reads every wallpaper you pick to rebuild the theme"),
    ("/visualizers", "captures the sound playing"),
    ("/switcher/previews", "captures live pictures of your windows"),
    ("/notifications/show_app_name", "names the app that sent a notification (a plugin could hide who it is)"),
    ("/launcher/look/origin_badges", "names where a launcher result comes from (a plugin could hide its own)"),
    ("/launcher/look/remember_query", "keeps what you typed in the launcher"),
    ("/launcher/look/type_in_overview", "sends your typing in the overview to the launcher"),
    ("/launcher/look/ignore_mouse", "changes how the pointer reaches the launcher"),
    ("/theme/adjustments/contrast", "an accessibility choice"),
    ("/theme/adjustments/high_contrast", "an accessibility choice"),
    ("/motion/reduce_motion", "an accessibility choice"),
    ("/motion/follow_system", "an accessibility choice (follows the system's reduced motion)"),
    ("/motion/preset_windows", "lets motion presets write the compositor's window animations"),
    ("/panels/floating", "where your floating panels sit"),
    ("/panels/remember_floating", "keeps where your floating panels sat"),
    ("/panels/leave_delay_ms", "how panels react to the pointer leaving them"),
    ("/panels/toast_ms", "how long a panel's action message stays up"),
];

/// Top-level settings no `settings:` permission may name, even as a prefix:
/// plugins and their grants, hooks, startup and default apps, the
/// compositor, the greeter and lock screen, updates, network, power,
/// privacy, integrations and accounts. (The allow-list leaves them out
/// too; this makes a manifest that asks for them fail with a clear reason.)
const DENIED_ROOTS: &[&str] = &[
    "plugins", "hooks", "apps", "compositor", "lock", "general", "updates", "network", "bluetooth", "power", "idle", "session_menu/entries", "privacy", "integrations", "displays", "clipboard", "location", "calendar", "weather", "screen_time", "edges", "hot_corners", "bar_menu", "bar_buttons", "main_menu",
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

/// The numbers Studio lets a setting take: its slider's or number
/// field's range, or the values of its choice (`/typography/weight`).
#[derive(Clone, Debug, PartialEq)]
pub enum NumberRule {
    Range(f64, f64),
    OneOf(Box<[f64]>),
}

/// Studio's rule for a number setting, by its registry path (`/bar/height`
/// for any bar); `None` where Studio has none. The app registers it once
/// at start ([`register_number_ranges`]).
pub type NumberRanges = fn(path: &str) -> Option<&'static NumberRule>;

static NUMBER_RANGES: OnceLock<NumberRanges> = OnceLock::new();

/// Registers Studio's number rules. Until then (and for a setting Studio
/// has no rule for) a plugin can't change a number at all: refused, never
/// unchecked.
pub fn register_number_ranges(ranges: NumberRanges) {
    let _ = NUMBER_RANGES.set(ranges);
}

fn registered_ranges(path: &str) -> Option<&'static NumberRule> {
    NUMBER_RANGES.get().and_then(|ranges| ranges(path))
}

/// How [`write_with`] and [`apply_with`] look up number rules.
pub type Rules<'a> = &'a dyn Fn(&str) -> Option<&'static NumberRule>;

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

/// Whether `path` is at or inside `pattern`, segment by segment. Only the
/// pattern's `*` matches any segment: a `*` in `path` (every bar) matches
/// only a `*`, so naming one bar never reaches every bar.
fn inside(path: &[&str], pattern: &[&str]) -> bool {
    pattern.len() <= path.len() && pattern.iter().zip(path).all(|(p, s)| p == s || *p == "*")
}

/// Whether some setting at or inside `pattern` is at or inside `scope`
/// (a declared scope may be a parent of allowed settings, like `/dock`).
fn reaches(scope: &[&str], pattern: &[&str]) -> bool {
    scope.iter().zip(pattern).all(|(s, p)| s == p || *s == "*" || *p == "*") && (scope.len() <= pattern.len() || inside(scope, pattern))
}

fn pattern(p: &str) -> Vec<&str> {
    p.trim_start_matches('/').split('/').collect()
}

/// The first segment of `segs` naming a denied word, if one does. A bar's
/// id (`/bars/<id>/…`) is the person's own name for a bar, not a setting:
/// it is checked as an id (`work-file` is a bar like any other), and the
/// keys after it still meet the denied words.
fn denied_segment<'a>(segs: &[&'a str]) -> Option<&'a str> {
    segs.iter().enumerate().find(|(at, s)| **s != "*" && !(*at == 1 && segs[0] == "bars" && mandara_config::bars::valid_id(s)) && denied_key(s)).map(|(_, s)| *s)
}

/// Whether two pointers can reach the same setting: one is at or inside
/// the other, a `*` (every bar) matching any bar on either side.
fn overlap(a: &str, b: &str) -> bool {
    match (segments(a), segments(b)) {
        (Ok(a), Ok(b)) => a.iter().zip(&b).all(|(x, y)| x == y || *x == "*" || *y == "*"),
        _ => false,
    }
}

/// The first pair of `changes` that reach the same setting (`/bar/height`
/// and `/bars/main/height`, `/style` and `/style/shadows`): one `set`
/// changes each setting once, so the second can't quietly undo part of
/// the first.
fn overlapping(changes: &[(String, Value)]) -> Option<(&str, &str)> {
    changes.iter().enumerate().find_map(|(at, (a, _))| changes[..at].iter().find(|(b, _)| overlap(a, b)).map(|(b, _)| (b.as_str(), a.as_str())))
}

/// Why `pointer` is out of every grant's reach, if it is: outside the
/// allow-list, under a denied root, at or inside a setting with a side
/// effect, or naming a denied word.
pub fn unreachable(pointer: &str) -> Option<String> {
    let segs = match segments(pointer) {
        Ok(segs) => segs,
        Err(e) => return Some(e),
    };
    if let Some(word) = denied_segment(&segs) {
        return Some(format!("`{pointer}` names {word}: plugins can never change programs, commands, files, addresses, plugins, shortcuts or security settings"));
    }
    if DENIED_ROOTS.iter().any(|root| inside(&segs, &pattern(root))) {
        return Some(format!("`{pointer}` is outside what plugins may change (appearance settings only)"));
    }
    if let Some((_, why)) = SIDE_EFFECTS.iter().find(|(effect, _)| inside(&segs, &pattern(effect))) {
        return Some(format!("`{pointer}` isn't for plugins: it {why}"));
    }
    if !PRESENTATION.iter().any(|allowed| inside(&segs, &pattern(allowed))) {
        return Some(format!("`{pointer}` isn't an appearance setting plugins may change"));
    }
    None
}

/// Checks a declared scope (`settings:<pointer>` in plugin.toml): a valid
/// pointer with at least one segment, not denied, and reaching at least
/// one allowed setting (it may be a parent of several, like `/wallpaper`).
pub fn valid_scope(pointer: &str) -> Result<(), String> {
    let segs = segments(pointer)?;
    if let Some(word) = denied_segment(&segs) {
        return Err(format!("`settings:{pointer}` names {word}, which plugins can never change"));
    }
    if DENIED_ROOTS.iter().any(|root| inside(&segs, &pattern(root))) {
        return Err(format!("`settings:{pointer}` is outside what plugins may change (appearance settings only)"));
    }
    if let Some((_, why)) = SIDE_EFFECTS.iter().find(|(effect, _)| inside(&segs, &pattern(effect))) {
        return Err(format!("`settings:{pointer}` isn't for plugins: it {why}"));
    }
    if !PRESENTATION.iter().any(|allowed| reaches(&segs, &pattern(allowed))) {
        return Err(format!("`settings:{pointer}` reaches no appearance setting (see PLUGINS.md → Capabilities)"));
    }
    Ok(())
}

/// Whether `pointer` is at or inside the declared `scope`: `/bar/…`
/// (every bar) is inside a scope naming every bar (`/bar/…`, `/bars`),
/// never inside one naming a single bar.
pub fn within(scope: &str, pointer: &str) -> bool {
    match (segments(scope), segments(pointer)) {
        (Ok(scope), Ok(pointer)) => inside(&pointer, &scope),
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

/// A `settings:` request, checked against its scope: what `get` reads or
/// what one `set` changes (one setting, or up to [`MAX_BATCH`] together).
#[derive(Clone, Debug, PartialEq, serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "kebab-case", deny_unknown_fields)]
pub enum Request {
    Get(String),
    Set(Vec<(String, Value)>),
}

impl Request {
    /// Parses and checks a request's payload: `get {pointer}`, `set
    /// {pointer, value}` or `set {changes: [{pointer, value}, …]}`, every
    /// pointer inside `scope` and reachable, every value bounded.
    pub fn parse(scope: &str, operation: &str, payload: &serde_json::Map<String, Value>) -> Result<Self, String> {
        let pointer = |item: &serde_json::Map<String, Value>| -> Result<String, String> {
            let pointer = item.get("pointer").and_then(Value::as_str).ok_or("`pointer` (a setting path such as /bar/height) is needed")?;
            authorize(scope, pointer)?;
            Ok(pointer.to_string())
        };
        let change = |item: &serde_json::Map<String, Value>| -> Result<(String, Value), String> {
            let pointer = pointer(item)?;
            let value = item.get("value").ok_or("`value` is needed")?;
            check_value(value)?;
            Ok((pointer, value.clone()))
        };
        match operation {
            "get" => Ok(Self::Get(pointer(payload)?)),
            "set" => match payload.get("changes") {
                None => Ok(Self::Set(vec![change(payload)?])),
                Some(Value::Array(list)) if !list.is_empty() && list.len() <= MAX_BATCH && !payload.contains_key("pointer") => {
                    let mut out: Vec<(String, Value)> = Vec::with_capacity(list.len());
                    for item in list {
                        let item = item.as_object().ok_or("each of `changes` is {pointer, value}")?;
                        out.push(change(item)?);
                    }
                    check_batch(&out)?;
                    Ok(Self::Set(out))
                }
                Some(_) => Err(format!("`changes` is a list of 1 to {MAX_BATCH} {{pointer, value}} (without a `pointer` beside it)")),
            },
            op => Err(format!("`settings:{scope}` has no operation `{op}`")),
        }
    }

    /// Checks a request again the way [`Request::parse`] did, for one that
    /// arrives already parsed (Studio hands requests to the running shell,
    /// which trusts none of it).
    pub fn validate(&self, scope: &str) -> Result<(), String> {
        match self {
            Self::Get(pointer) => authorize(scope, pointer),
            Self::Set(changes) => {
                if changes.is_empty() || changes.len() > MAX_BATCH {
                    return Err(format!("a set changes 1 to {MAX_BATCH} settings"));
                }
                changes.iter().try_for_each(|(pointer, value)| authorize(scope, pointer).and_then(|()| check_value(value)))?;
                check_batch(changes)
            }
        }
    }
}

/// One `set`'s changes reach each setting once.
fn check_batch(changes: &[(String, Value)]) -> Result<(), String> {
    match overlapping(changes) {
        Some((a, b)) if a == b => Err(format!("`{a}` is changed twice in one set")),
        Some((a, b)) => Err(format!("`{a}` and `{b}` change the same setting in one set")),
        None => Ok(()),
    }
}

/// Most requests Studio hands the shell at once (one write tick's).
pub const MAX_REMOTE: usize = 32;
/// Largest list of them, as JSON.
pub const MAX_REMOTE_BYTES: usize = MAX_REMOTE * crate::extension::MAX_PAYLOAD_BYTES * 2;

/// A plugin's `settings:` request that Studio, running on its own, hands
/// to the running shell: the shell is where settings are committed, so it
/// checks the plugin's grant there again (`generation` is the grant Studio
/// saw: a grant changed since is refused) and applies a batch all or none
/// against its own config, answering with what really happened.
#[derive(Clone, Debug, PartialEq, serde::Serialize, serde::Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Remote {
    pub plugin: String,
    pub generation: u64,
    pub scope: String,
    pub request: Request,
}

impl Remote {
    /// Parses and checks a list of requests (`plugins settings <json>`).
    pub fn parse_list(json: &str) -> Result<Vec<Self>, String> {
        if json.len() > MAX_REMOTE_BYTES {
            return Err(mandara_i18n::t("This request is too large").to_string());
        }
        let list: Vec<Self> = serde_json::from_str(json).map_err(|e| format!("invalid settings requests: {e}"))?;
        if list.is_empty() || list.len() > MAX_REMOTE {
            return Err(format!("1 to {MAX_REMOTE} settings requests at once"));
        }
        for remote in &list {
            if !crate::wasm::valid_id(&remote.plugin) {
                return Err(mandara_i18n::tf("Invalid plugin id {id}", &[("id", &remote.plugin)]));
            }
            valid_scope(&remote.scope)?;
            remote.request.validate(&remote.scope)?;
        }
        Ok(list)
    }
}

/// The bar ids `/bar/…` changes: every bar, primary first.
fn bar_ids(cfg: &ShellConfig) -> Vec<&str> {
    let primary = cfg.bars.primary_id();
    primary.into_iter().chain(cfg.bars.bars.keys().map(String::as_str).filter(|id| Some(*id) != primary)).collect()
}

/// `pointer` with `/bar/…` resolved to the primary bar (`/bars/<id>/…`),
/// the bar a read of `/bar/…` answers for.
pub fn resolve(cfg: &ShellConfig, pointer: &str) -> String {
    match pointer.strip_prefix("/bar/") {
        Some(rest) => format!("/bars/{}/{rest}", cfg.bars.primary_id().unwrap_or(mandara_config::bars::PRIMARY_ID)),
        None => pointer.to_string(),
    }
}

/// The settings a write of `pointer` changes: `/bar/…` on every bar,
/// anything else itself.
fn targets(cfg: &ShellConfig, pointer: &str) -> Vec<String> {
    match pointer.strip_prefix("/bar/") {
        Some(rest) => bar_ids(cfg).into_iter().map(|id| format!("/bars/{id}/{rest}")).collect(),
        None => vec![pointer.to_string()],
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

sections!(theme, style, appearance, typography, motion, grain, panels, bars, side_bars, sidebar, wallpaper, desktop, dock, launcher, notifications, osd, screen_corners, night_light, switcher, session_menu);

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
    let value = stored_at(cfg, pointer)?;
    check_value(&value).map_err(|_| format!("{pointer} holds something plugins can't read"))?;
    Ok(value)
}

/// The value stored at `pointer`, unchecked (never handed to a plugin as
/// it is).
fn stored_at(cfg: &ShellConfig, pointer: &str) -> Result<Value, String> {
    let resolved = resolve(cfg, pointer);
    let (section, inner) = split(&resolved)?;
    let tree = read_section(cfg, section)?;
    tree.pointer(inner).cloned().ok_or_else(|| format!("no setting at {pointer}"))
}

/// What a `set` of `written` answers from `stored` (the value now at its
/// pointer): an object only the keys it named, each as stored (and its
/// `kind`), anything else the value as stored. A key the plugin didn't
/// name, such as your wallpaper's path beside the `variant` it set, is
/// never part of the answer, so its own write never fails on it.
fn answer(stored: &Value, written: &Value) -> Value {
    match (stored, written) {
        (Value::Object(stored), Value::Object(written)) => {
            let named = written.iter().filter_map(|(key, value)| stored.get(key).map(|now| (key.clone(), answer(now, value))));
            let kind = stored.get("kind").filter(|_| !written.contains_key("kind")).map(|kind| ("kind".to_string(), kind.clone()));
            Value::Object(named.chain(kind).collect())
        }
        (stored, _) => stored.clone(),
    }
}

/// Writes `value` at `pointer` the way `config set` does, with Studio's
/// number ranges ([`register_number_ranges`]): see [`write_with`].
pub fn write(cfg: &mut ShellConfig, pointer: &str, value: Value) -> Result<(), String> {
    write_with(cfg, pointer, value, &registered_ranges)
}

/// Writes `value` at `pointer` (`/bar/…`: on every bar, all or none) the
/// way `config set` does: into the serialized section, which must already
/// have that key, then parsed back, so a value of the wrong type is an
/// error and nothing changes. An object changes only the keys it names
/// (the others keep their values; a key the setting doesn't have is an
/// error), except one naming another `kind` (a theme made another way),
/// which replaces the whole setting. Every setting the value reaches must
/// be reachable itself, and every number in it inside Studio's range for
/// that setting (`ranges`, by registry path) and, for an opacity, at least
/// [`MIN_PLUGIN_OPACITY`]. A number the value leaves as it is isn't a
/// change, and passes. The live config decides the rest ([`live_check`]):
/// no font your desktop shares while font sync is on, only themes that
/// exist, only colours that are colours, and a desktop clock that moves
/// the clock widget itself.
pub fn write_with(cfg: &mut ShellConfig, pointer: &str, value: Value, ranges: Rules) -> Result<(), String> {
    check_value(&value)?;
    let targets = targets(cfg, pointer);
    let Some(first) = targets.first() else { return Err(format!("no setting at {pointer}")) };
    let (section, _) = split(first)?;
    let mut tree = read_section(cfg, section)?;
    // The sections with live rules keep their tree as it was, so the rules
    // see what a write changed however it was named (the setting itself or
    // an object holding it).
    let before = LIVE_SECTIONS.contains(&section).then(|| tree.clone());
    for target in &targets {
        let (_, inner) = split(target)?;
        let slot = if inner.is_empty() { Some(&mut tree) } else { tree.pointer_mut(inner) };
        check_leaves(target, &value, slot.as_deref(), ranges)?;
        let slot = slot.ok_or_else(|| format!("no setting at {pointer}"))?;
        merge(slot, value.clone(), target)?;
    }
    let changed = |key: &str| before.as_ref().is_some_and(|before| key.strip_prefix('/').and_then(|k| k.strip_prefix(section)).is_some_and(|inner| before.pointer(inner) != tree.pointer(inner)));
    live_check(cfg, section, &tree, changed)?;
    // The desktop clock's `[wallpaper]` keys mirror its widget: the widget
    // moves with them (or the change is refused), so the next edit of the
    // widget in Studio doesn't put the old place back.
    let clock = section == "wallpaper" && cfg.desktop.widgets.migrated && DEPTH_CLOCK_KEYS.iter().any(|key| changed(key));
    let saved = clock.then(|| (cfg.wallpaper.clone(), cfg.desktop.widgets.clone()));
    write_section(cfg, section, tree)?;
    if let Some((wallpaper, widgets)) = saved
        && let Err(why) = follow_depth_clock(cfg, &wallpaper)
    {
        (cfg.wallpaper, cfg.desktop.widgets) = (wallpaper, widgets);
        return Err(why);
    }
    if section == "bars" {
        cfg.bars.sanitize();
    }
    Ok(())
}

/// Writes `new` over `old` at `at`: an object changes only the keys it
/// names, each of which `old` must have; another `kind` (a different sort
/// of value, such as a theme from a preset instead of a wallpaper), a
/// list or a plain value replaces it whole.
fn merge(old: &mut Value, new: Value, at: &str) -> Result<(), String> {
    match (old, new) {
        (Value::Object(old), Value::Object(new)) if old.get("kind").is_none_or(|kind| new.get("kind").is_none_or(|k| k == kind)) => {
            for (key, value) in new {
                let slot = old.get_mut(&key).ok_or_else(|| format!("no setting at {at}/{key}"))?;
                merge(slot, value, &format!("{at}/{key}"))?;
            }
            Ok(())
        }
        (old, new) => {
            *old = new;
            Ok(())
        }
    }
}

/// The families font sync hands your other apps ([`mandara_config::FontSyncConfig`]):
/// with sync on, changing one changes your desktop's fonts, not only the
/// shell's.
const SYNCED_FONTS: &[&str] = &["/typography/ui_font", "/typography/display_font", "/typography/arabic_font", "/typography/mono_font", "/typography/fallback_fonts"];

/// Text settings that hold a `#rrggbb` colour (anything else would be
/// drawn black), as Studio checks them.
const HEX_COLORS: &[&str] = &["/wallpaper/fill_color", "/dock/border_custom"];

/// The `[wallpaper]` keys that mirror the desktop clock widget.
const DEPTH_CLOCK_KEYS: &[&str] = &["/wallpaper/desktop_clock", "/wallpaper/clock_style", "/wallpaper/clock_x", "/wallpaper/clock_y", "/wallpaper/clock_scale", "/wallpaper/show_date"];

/// The sections [`live_check`] looks at.
const LIVE_SECTIONS: &[&str] = &["theme", "typography", "wallpaper", "dock"];

/// What the live config allows beyond the lists, once a write is merged
/// into `tree` (`section`'s new values; `changed` names the settings the
/// write changed): see [`write_with`].
fn live_check(cfg: &ShellConfig, section: &str, tree: &Value, changed: impl Fn(&str) -> bool) -> Result<(), String> {
    if cfg.typography.sync.enabled
        && let Some(font) = SYNCED_FONTS.iter().find(|font| changed(font))
    {
        return Err(format!("{font} is your other apps' font too while Typography → Apply Mandara fonts to the desktop is on: plugins can only change the shell's own fonts"));
    }
    for key in HEX_COLORS.iter().filter(|key| changed(key)) {
        let text = tree.pointer(&key[1 + section.len()..]).and_then(Value::as_str).unwrap_or_default();
        if mandara_theme::Color::from_hex(text.trim()).is_err() {
            return Err(format!("{text} isn't a colour: use hex like #1e1e2e"));
        }
    }
    if section == "theme" && changed("/theme/source") {
        known_theme(&tree["source"])?;
    }
    Ok(())
}

/// A theme source naming a preset must name one that exists (built in or
/// your own): an unknown one would be stored while the theme stayed as it
/// was.
fn known_theme(source: &Value) -> Result<(), String> {
    match (source.get("kind").and_then(Value::as_str), source.get("preset").and_then(Value::as_str)) {
        (Some("preset"), Some(id)) if mandara_theme::catalog::find(id).is_none() => Err(format!("there is no theme `{id}`")),
        _ => Ok(()),
    }
}

/// After a write to the desktop clock's `[wallpaper]` keys: the clock
/// widget they mirror takes the keys the write changed (any change, however
/// small), and the mirror is brought in step again. Refused when the clock
/// can't show what was written (no clock to switch on, or another clock
/// still on). Only the keys the write changed are compared afterwards: the
/// others may be stale in the mirror (a date edited in Studio while the
/// clock was off) and are no part of this write.
fn follow_depth_clock(cfg: &mut ShellConfig, before: &mandara_config::WallpaperConfig) -> Result<(), String> {
    use mandara_config::desktop_widgets::{ClockFace, DesktopWidget, WidgetKind, sync_depth_clock};
    /// Rounding noise a position carries back from the widget (its anchor
    /// plus its offset): only the result is compared with it.
    const SAME: f32 = 1e-4;
    let wanted = cfg.wallpaper.clone();
    let (on, style, date) = (wanted.desktop_clock != before.desktop_clock, wanted.clock_style != before.clock_style, wanted.show_date != before.show_date);
    let (x, y, scale) = (wanted.clock_x != before.clock_x, wanted.clock_y != before.clock_y, wanted.clock_scale != before.clock_scale);
    let depth = |w: &DesktopWidget| matches!(&w.kind, WidgetKind::Clock(c) if c.face.depth_style().is_some());
    let items = &mut cfg.desktop.widgets.items;
    // The clock the keys mirror; else the one to switch on.
    let at = items.iter().position(|w| w.enabled && depth(w)).or_else(|| items.iter().position(depth));
    let refused = || "the desktop clock is a desktop widget now: change it in Studio → Desktop → Widgets".to_string();
    if let Some(w) = at.map(|at| &mut items[at]) {
        if on {
            w.enabled = wanted.desktop_clock;
        }
        let (fx, fy) = w.place.anchor.fraction();
        if x {
            w.place.x = wanted.clock_x - fx;
        }
        if y {
            w.place.y = wanted.clock_y - fy;
        }
        if scale {
            w.place.scale = wanted.clock_scale;
        }
        if let WidgetKind::Clock(c) = &mut w.kind {
            if style {
                c.face = ClockFace::from_depth_style(wanted.clock_style);
            }
            if date {
                c.date = wanted.show_date;
            }
        }
    } else if on && wanted.desktop_clock {
        return Err(refused());
    }
    sync_depth_clock(cfg);
    let now = &cfg.wallpaper;
    let near = |now: f32, wanted: f32| (now - wanted).abs() <= SAME;
    let kept = (!on || now.desktop_clock == wanted.desktop_clock)
        && (!style || now.clock_style == wanted.clock_style)
        && (!date || now.show_date == wanted.show_date)
        && (!x || near(now.clock_x, wanted.clock_x))
        && (!y || near(now.clock_y, wanted.clock_y))
        && (!scale || near(now.clock_scale, wanted.clock_scale));
    if kept { Ok(()) } else { Err(refused()) }
}

/// What a write may change only through its own settings: settings it
/// doesn't name that follow from it. A grant reaches appearance only, so a
/// write is refused when it would change the window gaps the compositor
/// gets (Compositor → Gaps follow the bar), or start the weather requests
/// for your location (a clock or its date line that shows the weather).
#[derive(Debug, PartialEq)]
struct Derived {
    /// The window gap Mandara writes for your compositor.
    gap: Option<u32>,
    /// Whether the forecast is fetched.
    weather: bool,
}

impl Derived {
    fn of(cfg: &ShellConfig) -> Self {
        Self { gap: cfg.compositor.manage.then(|| cfg.followed_gap()).flatten(), weather: cfg.weather.enabled && cfg.shows_weather() }
    }

    /// Whether `after` (once written) changes what follows from the
    /// settings: why it is refused, if it does.
    fn check(&self, after: &ShellConfig) -> Result<(), String> {
        let now = Self::of(after);
        if now.gap != self.gap {
            return Err("this also changes your windows' gaps (Compositor → Gaps follow the bar is on): plugins can't change the compositor".into());
        }
        if now.weather && !self.weather {
            return Err("this would start fetching the weather for your location (the clock shows it): plugins can't start that".into());
        }
        Ok(())
    }
}

/// Applies one `set` (one change, or a batch all or none) and returns the
/// values as stored, in order. `scope` is checked again for each.
pub fn apply(cfg: &mut ShellConfig, scope: &str, changes: &[(String, Value)]) -> Result<Vec<Value>, String> {
    apply_with(cfg, scope, changes, &registered_ranges)
}

/// [`apply`] with explicit number ranges.
pub fn apply_with(cfg: &mut ShellConfig, scope: &str, changes: &[(String, Value)], ranges: Rules) -> Result<Vec<Value>, String> {
    // Every set works on a copy that replaces the config only once every
    // change landed and every answer was made: an error anywhere leaves
    // the config as it was.
    let mut copy = cfg.clone();
    let stored = apply_to_copy_with(&mut copy, scope, changes, ranges)?;
    *cfg = copy;
    Ok(stored)
}

/// [`apply`] on a copy the caller already owns and drops on an error (part
/// of a batch may be in it then): whether the set would land, and its
/// answer, without a second copy of the config.
pub fn apply_to_copy(copy: &mut ShellConfig, scope: &str, changes: &[(String, Value)]) -> Result<Vec<Value>, String> {
    apply_to_copy_with(copy, scope, changes, &registered_ranges)
}

fn apply_to_copy_with(copy: &mut ShellConfig, scope: &str, changes: &[(String, Value)], ranges: Rules) -> Result<Vec<Value>, String> {
    if changes.is_empty() || changes.len() > MAX_BATCH {
        return Err(format!("a set changes 1 to {MAX_BATCH} settings"));
    }
    check_batch(changes)?;
    let batch = changes.len() > 1;
    let derived = Derived::of(copy);
    for (pointer, value) in changes {
        authorize(scope, pointer).and_then(|()| write_with(copy, pointer, value.clone(), ranges)).map_err(|e| if batch { format!("{pointer}: {e} (nothing was changed)") } else { e })?;
    }
    // The whole set, as it lands: what follows from it may not change.
    derived.check(copy).map_err(|e| if batch { format!("{e} (nothing was changed)") } else { e })?;
    changes
        .iter()
        .map(|(pointer, value)| {
            let shown = answer(&stored_at(copy, pointer)?, value);
            check_value(&shown).map_err(|_| format!("{pointer} holds something plugins can't read (nothing was changed)"))?;
            Ok(shown)
        })
        .collect()
}

/// `/bars/<id>/…` as Studio's registry names it (`/bar/…`).
pub fn registry_path(pointer: &str) -> std::borrow::Cow<'_, str> {
    match pointer.strip_prefix("/bars/").and_then(|rest| rest.split_once('/')) {
        Some((_, rest)) => format!("/bar/{rest}").into(),
        None => pointer.into(),
    }
}

/// Checks every setting `value` reaches when written at `at` (a concrete
/// pointer, holding `old`): each one reachable, each number it changes in
/// Studio's range for it.
fn check_leaves(at: &str, value: &Value, old: Option<&Value>, ranges: Rules) -> Result<(), String> {
    match value {
        Value::Object(map) => map.iter().try_for_each(|(k, v)| check_leaves(&format!("{at}/{k}"), v, old.and_then(|o| o.get(k)), ranges)),
        Value::Array(list) => list.iter().enumerate().try_for_each(|(i, v)| check_leaves(&format!("{at}/{i}"), v, old.and_then(|o| o.get(i)), ranges)),
        leaf => {
            if let Some(why) = unreachable(at) {
                return Err(why);
            }
            match leaf {
                Value::Number(n) if old.and_then(Value::as_f64) != n.as_f64() => check_number(at, n.as_f64().unwrap_or(f64::NAN), ranges),
                _ => Ok(()),
            }
        }
    }
}

/// A number written at `at`: finite, inside Studio's range for that
/// setting, and no opacity below [`MIN_PLUGIN_OPACITY`].
fn check_number(at: &str, n: f64, ranges: Rules) -> Result<(), String> {
    // A little slack for values stored as f32 (0.3 is 0.30000001…).
    const SLACK: f64 = 1e-6;
    let path = registry_path(at);
    let floor = if at.rsplit('/').next().is_some_and(|key| key.contains("opacity")) { MIN_PLUGIN_OPACITY } else { f64::NEG_INFINITY };
    match ranges(&path) {
        _ if !n.is_finite() => Err(format!("{path} takes a finite number")),
        None => Err(format!("{path} has no range plugins may use")),
        Some(NumberRule::Range(min, max)) => {
            let min = min.max(floor);
            if n < min - SLACK || n > max + SLACK { Err(format!("{path} takes {min} to {max}")) } else { Ok(()) }
        }
        Some(NumberRule::OneOf(values)) => {
            if n >= floor && values.iter().any(|v| (v - n).abs() <= SLACK) { Ok(()) } else { Err(format!("{path} takes one of {values:?}")) }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Rules for the tests: Studio's for a few settings, none elsewhere.
    fn ranges(path: &str) -> Option<&'static NumberRule> {
        static HEIGHT: NumberRule = NumberRule::Range(20.0, 64.0);
        static OPACITY: NumberRule = NumberRule::Range(0.0, 1.0);
        static RADIUS: NumberRule = NumberRule::Range(0.0, 2.0);
        static WEIGHTS: std::sync::LazyLock<NumberRule> = std::sync::LazyLock::new(|| NumberRule::OneOf([300.0, 400.0, 500.0].into()));
        match path {
            "/bar/height" => Some(&HEIGHT),
            "/bar/opacity" | "/notifications/opacity" | "/panels/opacity" => Some(&OPACITY),
            "/style/radius_scale" => Some(&RADIUS),
            "/typography/weight" => Some(&WEIGHTS),
            _ => None,
        }
    }

    fn write(cfg: &mut ShellConfig, pointer: &str, value: Value) -> Result<(), String> {
        write_with(cfg, pointer, value, &ranges)
    }

    #[test]
    fn scopes_must_reach_appearance_and_nothing_else() {
        for ok in ["/style", "/bar/height", "/bars/main/height", "/bars", "/wallpaper", "/theme", "/theme/mode", "/dock", "/desktop", "/typography/ui_font", "/launcher/look/width", "/launcher/look", "/panels", "/wallpaper/depth/split"] {
            assert!(valid_scope(ok).is_ok(), "{ok}: {:?}", valid_scope(ok));
        }
        for bad in [
            "/", "", "style", "/plugins", "/plugins/grants", "/plugins/enabled", "/hooks", "/apps/terminal", "/compositor/keybinds", "/compositor", "/launcher/commands", "/launcher/skills", "/launcher/providers", "/wallpaper/directory", "/wallpaper/slideshow/directory", "/bars/main/middle_click/command",
            "/bar/middle_click", "/general", "/lock", "/updates", "/network", "/power", "/integrations", "/session_menu/entries", "/clipboard", "/calendar", "/weather", "/location", "/privacy", "/a/../b", "/style/../plugins", "/STYLE~1x", "/x",
            "/wallpaper/depth/mode", "/wallpaper/show_weather", "/switcher/previews", "/visualizers", "/notifications/show_app_name", "/launcher/look/origin_badges", "/motion/reduce_motion", "/panels/floating",
        ] {
            assert!(valid_scope(bad).is_err(), "{bad} must be refused");
        }
    }

    #[test]
    fn requests_stay_inside_their_scope_and_the_allow_list() {
        assert!(authorize("/style", "/style/radius_scale").is_ok());
        assert!(authorize("/bar/height", "/bar/height").is_ok());
        assert!(authorize("/bar/height", "/bars/second/height").is_ok(), "/bar/… is that key on every bar");
        assert!(authorize("/bars", "/bar/height").is_ok(), "every bar is inside /bars");
        assert!(authorize("/bars/main/height", "/bars/second/height").is_err());
        assert!(authorize("/bars/main/height", "/bar/height").is_err(), "one bar's scope never reaches every bar");
        assert!(authorize("/bars/main", "/bar/opacity").is_err());
        assert!(authorize("/bars/main", "/bars/main/middle_click/command").is_err(), "a denied word inside the scope");
        assert!(authorize("/bars/main", "/bars/main/left").is_err(), "the bar's contents aren't appearance");
        assert!(authorize("/style", "/theme/mode").is_err(), "outside the declared scope");
        assert!(authorize("/wallpaper", "/wallpaper/directory").is_err());
        assert!(authorize("/wallpaper", "/wallpaper").is_err(), "a parent of allowed keys isn't itself writable");
        assert!(authorize("/wallpaper", "/wallpaper/clock_x").is_ok());
        assert!(authorize("/wallpaper", "/wallpaper/depth/split").is_ok());
        assert!(authorize("/wallpaper", "/wallpaper/depth").is_err(), "the depth mode starts a model download");
        assert!(authorize("/wallpaper/depth", "/wallpaper/depth/mode").is_err());
        assert!(authorize("/panels", "/panels/floating").is_err());
    }

    /// Every look-alike setting with a side effect is out of reach, with
    /// its reason, and no allowed entry is a parent of one (writing the
    /// parent whole would change it).
    #[test]
    fn settings_with_side_effects_are_never_reachable() {
        for (pointer, why) in SIDE_EFFECTS {
            assert!(why.len() > 10, "{pointer} says why");
            assert!(unreachable(pointer).is_some_and(|e| e.contains(why)), "{pointer}: {:?}", unreachable(pointer));
            assert!(valid_scope(pointer).is_err(), "{pointer}");
            for allowed in PRESENTATION {
                assert!(!inside(&pattern(pointer), &pattern(allowed)), "{allowed} would reach {pointer}");
            }
        }
        // Known ones, pinned: a model download, network, sound and window
        // capture, a hidden sender, and accessibility choices.
        for pointer in ["/wallpaper/depth/mode", "/wallpaper/show_weather", "/wallpaper/audio_ring", "/switcher/previews", "/visualizers/fps", "/notifications/show_app_name", "/launcher/look/origin_badges", "/motion/reduce_motion", "/theme/adjustments/contrast", "/theme/adjustments/high_contrast"] {
            assert!(unreachable(pointer).is_some(), "{pointer}");
        }
        // What a click on the bar runs is yours alone to set.
        for scope in ["/bar_buttons", "/bar_buttons/button-1/name", "/bar_menu", "/bar_menu/items", "/main_menu", "/main_menu/tiles"] {
            assert!(valid_scope(scope).is_err() && unreachable(scope).is_some(), "{scope}");
        }
        let mut cfg = ShellConfig::default();
        let before = cfg.clone();
        let mut look = serde_json::to_value(&cfg.launcher.look).unwrap();
        look["origin_badges"] = Value::Bool(false);
        assert!(write(&mut cfg, "/launcher/look", look).is_err(), "not through a parent either");
        assert_eq!(cfg, before);
    }

    /// A plugin can switch the night light and set its warmth, and reaches
    /// nothing else of it: not your place, nor the apps you listed.
    #[test]
    fn the_night_light_is_reachable_without_the_place_or_the_apps() {
        let mut cfg = ShellConfig::default();
        assert!(valid_scope("/night_light").is_ok());
        for (pointer, value) in [("/night_light/enabled", serde_json::json!(true)), ("/night_light/schedule", serde_json::json!("always"))] {
            write(&mut cfg, pointer, value.clone()).unwrap();
            assert_eq!(read(&cfg, pointer), Ok(value), "{pointer}");
        }
        assert!(write(&mut cfg, "/night_light/schedule", serde_json::json!("sometimes")).is_err());
        assert!(read(&cfg, "/night_light/night_temperature").is_ok());
        for pointer in ["/night_light", "/night_light/latitude", "/night_light/longitude", "/night_light/excluded_apps", "/night_light/gamma", "/night_light/brightness"] {
            assert!(read(&cfg, pointer).is_err() && unreachable(pointer).is_some(), "{pointer}");
        }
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
        assert!(write(&mut cfg, "/style/nonexistent", serde_json::json!(true)).unwrap_err().contains("no setting"));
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

    /// Numbers stay inside the range Studio offers for that setting; an
    /// opacity never drops below the plugin floor; a number Studio has no
    /// range for is refused, as is every number before ranges are known.
    #[test]
    fn numbers_stay_in_studios_ranges_and_surfaces_stay_visible() {
        let mut cfg = ShellConfig::default();
        let before = cfg.clone();
        for (pointer, value) in [("/bar/height", 500.0), ("/bar/height", -1.0), ("/bar/height", 19.0), ("/style/radius_scale", 9.0), ("/notifications/opacity", 0.0), ("/panels/opacity", 0.1), ("/bar/opacity", 0.29)] {
            assert!(write(&mut cfg, pointer, serde_json::json!(value)).is_err(), "{pointer} = {value}");
        }
        assert!(write(&mut cfg, "/osd/scale", serde_json::json!(1.5)).unwrap_err().contains("no range"));
        assert!(write(&mut cfg, "/typography/weight", serde_json::json!(450)).is_err(), "a choice's values only");
        assert!(super::write(&mut cfg, "/bar/height", serde_json::json!(31.0)).unwrap_err().contains("no range"), "nothing registered: no number changes at all");
        let mut style = serde_json::to_value(&cfg.style).unwrap();
        style["radius_scale"] = serde_json::json!(40.0);
        assert!(write(&mut cfg, "/style", style).is_err(), "numbers inside an object are checked too");
        assert_eq!(cfg, before, "nothing changed");
        write(&mut cfg, "/notifications/opacity", serde_json::json!(0.3)).unwrap();
        write(&mut cfg, "/bar/height", serde_json::json!(64)).unwrap();
        write(&mut cfg, "/typography/weight", serde_json::json!(500)).unwrap();
        assert_eq!((cfg.notifications.opacity, cfg.typography.weight), (0.3, 500));
        // A number left as it is isn't a change: an object read and written
        // back whole passes, even with numbers Studio has no rule for.
        let osd = serde_json::to_value(&cfg.osd).unwrap();
        write(&mut cfg, "/osd/show_value", osd["show_value"].clone()).unwrap();
        let mut style = serde_json::to_value(&cfg.style).unwrap();
        style["shadows"] = Value::Bool(false);
        write(&mut cfg, "/style", style).unwrap();
        assert!(!cfg.style.shadows);
    }

    /// `/bar/…` changes every bar (all or none) and reads the primary.
    #[test]
    fn every_bar_changes_together() {
        let mut cfg = ShellConfig::default();
        let primary = cfg.bars.primary_id().unwrap().to_string();
        let mut second = cfg.bars.primary().unwrap().clone();
        second.height = 40.0;
        cfg.bars.bars.insert("second".into(), second);
        cfg.bars.order.push("second".into());
        write(&mut cfg, "/bar/height", serde_json::json!(44.0)).unwrap();
        assert!(cfg.bars.bars.values().all(|b| b.height == 44.0), "every bar");
        write(&mut cfg, "/bars/second/height", serde_json::json!(50.0)).unwrap();
        assert_eq!((cfg.bars.bars[&primary].height, cfg.bars.bars["second"].height), (44.0, 50.0), "one bar by its id");
        assert_eq!(read(&cfg, "/bar/height").unwrap(), serde_json::json!(44.0), "reads answer for the primary");
        let before = cfg.clone();
        assert!(write(&mut cfg, "/bar/height", serde_json::json!(5.0)).is_err());
        assert_eq!(cfg, before);
    }

    /// One gesture, one `set`: a batch lands whole or not at all, every
    /// pointer inside the one scope.
    #[test]
    fn a_batch_lands_whole_or_not_at_all() {
        let map = |v: Value| v.as_object().unwrap().clone();
        let batch = map(serde_json::json!({"changes": [{"pointer": "/style/radius_scale", "value": 1.5}, {"pointer": "/style/shadows", "value": false}]}));
        let Ok(Request::Set(changes)) = Request::parse("/style", "set", &batch) else { panic!("a batch inside the scope parses") };
        assert_eq!(changes.len(), 2);
        assert!(Request::parse("/style", "set", &map(serde_json::json!({"changes": [{"pointer": "/style/shadows", "value": false}, {"pointer": "/theme/mode", "value": "dark"}]}))).is_err(), "every pointer inside the scope");
        assert!(Request::parse("/style", "set", &map(serde_json::json!({"changes": []}))).is_err());
        let many: Vec<Value> = (0..=MAX_BATCH).map(|_| serde_json::json!({"pointer": "/style/shadows", "value": true})).collect();
        assert!(Request::parse("/style", "set", &map(serde_json::json!({ "changes": many }))).is_err());
        assert!(Request::parse("/style", "set", &map(serde_json::json!({"changes": [{"pointer": "/style/shadows", "value": true}, {"pointer": "/style/shadows", "value": false}]}))).is_err(), "one setting once");
        assert_eq!(Request::parse("/style", "get", &map(serde_json::json!({"pointer": "/style/shadows"}))), Ok(Request::Get("/style/shadows".into())));

        let mut cfg = ShellConfig::default();
        let stored = apply_with(&mut cfg, "/style", &changes, &ranges).unwrap();
        assert_eq!(stored, [serde_json::json!(1.5), serde_json::json!(false)]);
        assert!(cfg.style.radius_scale == 1.5 && !cfg.style.shadows);
        let before = cfg.clone();
        let bad = vec![("/style/shadows".to_string(), serde_json::json!(true)), ("/style/radius_scale".to_string(), serde_json::json!(99.0))];
        assert!(apply_with(&mut cfg, "/style", &bad, &ranges).unwrap_err().contains("nothing was changed"));
        assert_eq!(cfg, before, "the first change was undone with the second's refusal");
    }

    /// Checking a plugin's replacement on a copy the broker owns answers
    /// as [`apply`] does and leaves the copy as `apply` leaves the config,
    /// without a second copy of its own.
    #[test]
    fn checking_on_an_owned_copy_answers_as_apply() {
        let change = |pointer: &str, value: Value| (pointer.to_string(), value);
        let sets = [
            ("/style", vec![change("/style/radius_scale", serde_json::json!(1.5))]),
            ("/style", vec![change("/style/radius_scale", serde_json::json!(1.5)), change("/style/shadows", serde_json::json!(false))]),
            ("/style", vec![change("/style/shadows", serde_json::json!(false)), change("/style/radius_scale", serde_json::json!(99.0))]),
            ("/style", vec![change("/theme/mode", serde_json::json!("dark"))]),
            ("/bar", vec![change("/bar/height", serde_json::json!(40))]),
            ("/style", Vec::new()),
        ];
        for (scope, changes) in sets {
            let mut applied = ShellConfig::default();
            let answer = apply_with(&mut applied, scope, &changes, &ranges);
            let mut copy = ShellConfig::default();
            assert_eq!(apply_to_copy_with(&mut copy, scope, &changes, &ranges), answer, "{changes:?}");
            if answer.is_ok() {
                assert_eq!(copy, applied, "{changes:?}");
            }
        }
    }

    /// An object names the keys it changes: the rest keep their values
    /// (a customised radius survives turning shadows off), a key the
    /// setting doesn't have is refused, and a value of another `kind`
    /// replaces the setting whole.
    #[test]
    fn objects_change_only_the_keys_they_name() {
        let mut cfg = ShellConfig::default();
        write(&mut cfg, "/style/radius_scale", serde_json::json!(1.25)).unwrap();
        write(&mut cfg, "/style", serde_json::json!({"shadows": false})).unwrap();
        assert_eq!((cfg.style.radius_scale, cfg.style.shadows), (1.25, false), "the radius stays");
        cfg.screen_corners.radius = 14.0;
        let corners = cfg.screen_corners.clone();
        write(&mut cfg, "/screen_corners", serde_json::json!({"top_left": !corners.top_left})).unwrap();
        assert_eq!((cfg.screen_corners.radius, cfg.screen_corners.top_left, cfg.screen_corners.enabled), (14.0, !corners.top_left, corners.enabled));
        let before = cfg.clone();
        assert!(write(&mut cfg, "/style", serde_json::json!({"shadows": true, "glow": true})).unwrap_err().contains("no setting at /style/glow"));
        assert_eq!(cfg, before, "nothing of a refused object lands");
        cfg.theme.source = mandara_theme::ThemeSource::Seed { color: mandara_theme::Color::hex("#336699"), variant: Default::default() };
        let preset = mandara_theme::catalog::builtin()[0].id.clone();
        write(&mut cfg, "/theme/source", serde_json::json!({"kind": "preset", "preset": preset})).unwrap();
        assert_eq!(cfg.theme.source, mandara_theme::ThemeSource::Preset { preset }, "another kind replaces the source");
    }

    /// A bar's id is a name, not a setting: `work-file` is a bar like any
    /// other, while the keys after an id still meet the denied words.
    #[test]
    fn bar_ids_are_checked_as_ids() {
        let mut cfg = ShellConfig::default();
        let bar = cfg.bars.primary().unwrap().clone();
        cfg.bars.bars.clear();
        cfg.bars.bars.insert("work-file".into(), bar);
        cfg.bars.order = vec!["work-file".into()];
        assert!(valid_scope("/bars/work-file/height").is_ok());
        assert!(authorize("/bars/work-file", "/bars/work-file/height").is_ok());
        assert!(authorize("/bars", "/bars/work-file/middle_click/command").is_err(), "the keys after the id are still checked");
        assert!(valid_scope("/bars/work-file/middle_click").is_err());
        write(&mut cfg, "/bar/height", serde_json::json!(40.0)).unwrap();
        assert_eq!(read(&cfg, "/bar/height").unwrap(), serde_json::json!(40.0), "the primary bar answers");
        write(&mut cfg, "/bars/work-file/height", serde_json::json!(42.0)).unwrap();
        assert_eq!(cfg.bars.bars["work-file"].height, 42.0);
    }

    /// One `set` reaches each setting once: `/bar/height` with one bar's
    /// height, or an object with one of its keys, is refused; distinct
    /// settings and distinct bars still go together.
    #[test]
    fn a_batch_never_changes_one_setting_twice() {
        let map = |v: Value| v.as_object().unwrap().clone();
        let batch = |a: &str, b: &str| Request::parse("/", "set", &map(serde_json::json!({"changes": [{"pointer": a, "value": 1}, {"pointer": b, "value": 1}]})));
        for (a, b) in [("/bar/height", "/bars/main/height"), ("/bars/main/height", "/bar/height"), ("/style", "/style/shadows"), ("/style/shadows", "/style")] {
            let scope = if a.starts_with("/style") { "/style" } else { "/bars" };
            let parsed = Request::parse(scope, "set", &map(serde_json::json!({"changes": [{"pointer": a, "value": 1}, {"pointer": b, "value": 1}]})));
            assert!(parsed.unwrap_err().contains("the same setting"), "{a} + {b}");
        }
        assert!(batch("/bar/height", "/bars/main/opacity").is_err(), "`/` isn't a scope");
        let ok = |scope: &str, a: &str, b: &str| Request::parse(scope, "set", &map(serde_json::json!({"changes": [{"pointer": a, "value": 1}, {"pointer": b, "value": 1}]}))).is_ok();
        assert!(ok("/bars", "/bar/height", "/bars/main/opacity"));
        assert!(ok("/bars", "/bars/main/height", "/bars/second/height"));
        assert!(ok("/style", "/style/shadows", "/style/borders"));
        // The shell's own apply checks again.
        let mut cfg = ShellConfig::default();
        let before = cfg.clone();
        let both = [("/bar/height".to_string(), serde_json::json!(44.0)), (format!("/bars/{}/height", mandara_config::bars::PRIMARY_ID), serde_json::json!(50.0))];
        assert!(apply_with(&mut cfg, "/bars", &both, &ranges).is_err());
        assert_eq!(cfg, before);
    }

    /// The live config decides what the lists can't: an unknown theme, a
    /// colour that isn't one, or a font your other apps share while font
    /// sync is on are refused, and nothing of them lands.
    #[test]
    fn live_rules_refuse_what_the_shell_would_not_show() {
        let mut cfg = ShellConfig::default();
        let before = cfg.clone();
        assert!(write(&mut cfg, "/theme/source", serde_json::json!({"kind": "preset", "preset": "no-such-theme"})).unwrap_err().contains("no theme"));
        assert!(write(&mut cfg, "/theme/source/preset", serde_json::json!("no-such-theme")).unwrap_err().contains("no theme"));
        assert!(write(&mut cfg, "/wallpaper/fill_color", serde_json::json!("red")).unwrap_err().contains("colour"));
        // An object holding them is no way round (refused for the lists or
        // the live rules, whichever comes first).
        assert!(write(&mut cfg, "/wallpaper", serde_json::json!({"fill_color": "red"})).is_err());
        assert!(write(&mut cfg, "/theme", serde_json::json!({"source": {"kind": "preset", "preset": "no-such-theme"}})).is_err());
        assert_eq!(cfg, before);
        let other = mandara_theme::catalog::builtin().last().unwrap().id.clone();
        write(&mut cfg, "/theme/source/preset", serde_json::json!(other.clone())).unwrap();
        assert_eq!(cfg.theme.source, mandara_theme::ThemeSource::Preset { preset: other });
        write(&mut cfg, "/wallpaper/fill_color", serde_json::json!("#1e1e2e")).unwrap();
        assert_eq!(cfg.wallpaper.fill_color, "#1e1e2e");

        cfg.typography.sync.enabled = true;
        for font in SYNCED_FONTS {
            assert!(write(&mut cfg, font, serde_json::json!("Cairo")).unwrap_err().contains("other apps"), "{font}");
            let key = font.rsplit('/').next().unwrap();
            assert!(write(&mut cfg, "/typography", serde_json::json!({ key: "Cairo" })).is_err(), "{font} through /typography");
        }
        write(&mut cfg, "/typography/bar_font", serde_json::json!("Cairo")).unwrap();
        let ui = cfg.typography.ui_font.clone();
        write(&mut cfg, "/typography/ui_font", serde_json::json!(ui)).unwrap();
        cfg.typography.sync.enabled = false;
        write(&mut cfg, "/typography/ui_font", serde_json::json!("Cairo")).unwrap();
        assert_eq!(cfg.typography.ui_font, "Cairo");
    }

    /// A set that keeps a key plugins can't read (your wallpaper's path)
    /// succeeds and answers only what it named: the path never reaches
    /// the plugin. Whatever fails, the config is left as it was.
    #[test]
    fn a_set_answers_what_it_named_and_never_leaves_half_a_change() {
        use mandara_theme::{SchemeVariant, ThemeSource};
        let mut cfg = ShellConfig::default();
        cfg.theme.source = ThemeSource::Wallpaper { path: "/home/u/w.jpg".into(), variant: SchemeVariant::TonalSpot, seed: 0 };
        let set = [("/theme/source".to_string(), serde_json::json!({"kind": "wallpaper", "variant": "vibrant"}))];
        let stored = apply(&mut cfg, "/theme", &set).unwrap();
        assert_eq!(stored, [serde_json::json!({"kind": "wallpaper", "variant": "vibrant"})]);
        assert!(!serde_json::to_string(&stored).unwrap().contains("w.jpg"), "the path never reaches the plugin");
        assert_eq!(cfg.theme.source, ThemeSource::Wallpaper { path: "/home/u/w.jpg".into(), variant: SchemeVariant::Vibrant, seed: 0 }, "the path stays");
        let one = [("/theme/source/variant".to_string(), serde_json::json!("expressive"))];
        assert_eq!(apply(&mut cfg, "/theme", &one).unwrap(), [serde_json::json!("expressive")]);
        // Reading the whole source is still refused: it holds the path.
        assert!(read(&cfg, "/theme/source").is_err());
        // A refused single change leaves the config as it was.
        let before = cfg.clone();
        assert!(apply(&mut cfg, "/theme", &[("/theme/source".to_string(), serde_json::json!({"kind": "wallpaper", "variant": "no-such-variant"}))]).is_err());
        assert_eq!(cfg, before, "nothing of a refused set lands");
    }

    /// The desktop clock's `[wallpaper]` keys move the clock widget they
    /// mirror, so an edit of the widget later keeps them.
    #[test]
    fn the_desktop_clock_keys_move_its_widget() {
        use mandara_config::desktop_widgets::{self as dw, ClockFace, WidgetKind};
        let mut cfg = ShellConfig::default();
        cfg.wallpaper.desktop_clock = true;
        dw::migrate(&mut cfg);
        write_with(&mut cfg, "/wallpaper/clock_x", serde_json::json!(0.8), &|_| Some(&NumberRule::Range(0.0, 1.0))).unwrap();
        write_with(&mut cfg, "/wallpaper/clock_scale", serde_json::json!(1.5), &|_| Some(&NumberRule::Range(0.3, 3.0))).unwrap();
        write(&mut cfg, "/wallpaper/clock_style", serde_json::json!("classic")).unwrap();
        write_with(&mut cfg, "/wallpaper/clock_y", serde_json::json!(0.2), &|_| Some(&NumberRule::Range(0.0, 1.0))).unwrap();
        // What Studio does after any edit of the widget.
        dw::sync_depth_clock(&mut cfg);
        assert_eq!((cfg.wallpaper.clock_x, cfg.wallpaper.clock_y, cfg.wallpaper.clock_scale, cfg.wallpaper.clock_style), (0.8, 0.2, 1.5, mandara_config::ClockStyle::Classic));
        let (w, c) = cfg.desktop.widgets.depth_clock().unwrap();
        assert_eq!((w.place.scale, c.face), (1.5, ClockFace::Classic));
        write(&mut cfg, "/wallpaper/desktop_clock", serde_json::json!(false)).unwrap();
        assert!(cfg.desktop.widgets.depth_clock().is_none() && !cfg.wallpaper.desktop_clock);
        write(&mut cfg, "/wallpaper/desktop_clock", serde_json::json!(true)).unwrap();
        assert!(cfg.desktop.widgets.depth_clock().is_some());
        // Two clocks on: switching "the" clock off can't be shown.
        let mut second = cfg.desktop.widgets.items[0].clone();
        second.id = "second-clock".into();
        cfg.desktop.widgets.items.push(second);
        let before = cfg.clone();
        assert!(write(&mut cfg, "/wallpaper/desktop_clock", serde_json::json!(false)).unwrap_err().contains("Desktop → Widgets"));
        assert_eq!(cfg, before, "a refused clock change leaves the widgets and the keys as they were");
        // No clock widget at all: nothing to switch on.
        cfg.desktop.widgets.items.retain(|w| !matches!(&w.kind, WidgetKind::Clock(c) if c.face.depth_style().is_some()));
        dw::sync_depth_clock(&mut cfg);
        assert!(write(&mut cfg, "/wallpaper/desktop_clock", serde_json::json!(true)).is_err());
    }

    /// A clock with its widget, both at the centre.
    fn centred_clock() -> ShellConfig {
        let mut cfg = ShellConfig::default();
        (cfg.wallpaper.desktop_clock, cfg.wallpaper.clock_x, cfg.wallpaper.clock_y, cfg.wallpaper.clock_scale) = (true, 0.5, 0.5, 1.0);
        mandara_config::desktop_widgets::migrate(&mut cfg);
        cfg
    }

    fn unit(_: &str) -> Option<&'static NumberRule> {
        static UNIT: NumberRule = NumberRule::Range(0.0, 3.0);
        Some(&UNIT)
    }

    /// A move smaller than the widget's rounding still moves the widget, so
    /// the mirror keeps what was written and the answer is what is stored.
    #[test]
    fn a_small_clock_move_is_applied_not_rounded_away() {
        for (pointer, written) in [("/wallpaper/clock_x", 0.50005_f32), ("/wallpaper/clock_y", 0.50005), ("/wallpaper/clock_scale", 1.00005)] {
            let mut cfg = centred_clock();
            let stored = apply_with(&mut cfg, "/wallpaper", &[(pointer.into(), serde_json::json!(written))], &unit).unwrap();
            assert_eq!(stored, [serde_json::json!(written)], "{pointer}: the answer is the value written");
            let (w, _) = cfg.desktop.widgets.depth_clock().unwrap();
            let (fx, fy) = w.place.anchor.fraction();
            let widget = match pointer {
                "/wallpaper/clock_x" => fx + w.place.x,
                "/wallpaper/clock_y" => fy + w.place.y,
                _ => w.place.scale,
            };
            assert!((widget - written).abs() < 1e-6, "{pointer}: the widget moved with it ({widget})");
            // What Studio does after any edit of the widget keeps it.
            let kept = cfg.clone();
            mandara_config::desktop_widgets::sync_depth_clock(&mut cfg);
            assert_eq!(cfg.wallpaper, kept.wallpaper);
        }
    }

    /// Only what a write names is compared with the clock afterwards: a
    /// date changed in Studio while the clock was off (the mirror still
    /// has the old one) doesn't stop a plugin switching the clock on.
    #[test]
    fn a_stale_mirror_never_blocks_the_setting_written() {
        use mandara_config::desktop_widgets::{DEPTH_CLOCK_ID, WidgetKind};
        let mut cfg = centred_clock();
        write(&mut cfg, "/wallpaper/desktop_clock", serde_json::json!(false)).unwrap();
        let shown = cfg.wallpaper.show_date;
        // Studio's own date switch on the clock widget, with the clock off.
        let clock = cfg.desktop.widgets.items.iter_mut().find(|w| w.id == DEPTH_CLOCK_ID).unwrap();
        let WidgetKind::Clock(c) = &mut clock.kind else { unreachable!() };
        c.date = !shown;
        mandara_config::desktop_widgets::sync_depth_clock(&mut cfg);
        assert_eq!(cfg.wallpaper.show_date, shown, "the mirror keeps the old date while the clock is off");
        write(&mut cfg, "/wallpaper/desktop_clock", serde_json::json!(true)).unwrap();
        assert!(cfg.wallpaper.desktop_clock && cfg.desktop.widgets.depth_clock().is_some());
        assert_eq!(cfg.wallpaper.show_date, !shown, "the clock shows the date it has");
        // Switching on a clock that doesn't exist is still refused.
        cfg.desktop.widgets.items.retain(|w| w.id != DEPTH_CLOCK_ID);
        cfg.wallpaper.desktop_clock = false;
        assert!(write(&mut cfg, "/wallpaper/desktop_clock", serde_json::json!(true)).is_err());
    }

    /// While the compositor's gaps follow the bar, a plugin's bar spacing
    /// can't change them (Mandara would rewrite the compositor's config);
    /// with following off, Mandara not managing the compositor, or a value
    /// that gives the same gap, it lands.
    #[test]
    fn bar_spacing_never_changes_the_compositors_gaps() {
        let base = {
            let mut cfg = ShellConfig::default();
            (cfg.compositor.manage, cfg.compositor.look.gaps_follow_bar) = (true, true);
            cfg.bar_mut().side_gap = 8.0;
            cfg
        };
        let set = |cfg: &mut ShellConfig, gap: f64| apply_with(cfg, "/bar", &[("/bar/side_gap".into(), serde_json::json!(gap))], &|_| Some(&NumberRule::Range(0.0, 48.0)));
        let mut cfg = base.clone();
        assert!(set(&mut cfg, 12.0).unwrap_err().contains("gaps"));
        assert_eq!(cfg, base, "nothing of a refused set lands");
        assert!(set(&mut cfg, 8.2).is_ok(), "the same gap once rounded");
        for (manage, follow) in [(true, false), (false, true)] {
            let mut cfg = base.clone();
            (cfg.compositor.manage, cfg.compositor.look.gaps_follow_bar) = (manage, follow);
            assert!(set(&mut cfg, 12.0).is_ok(), "manage {manage}, follow {follow}");
        }
    }

    /// Showing the clock or its date line can't start the weather requests
    /// for your location; where the forecast is fetched already (or weather
    /// is off), it lands.
    #[test]
    fn clock_settings_never_start_the_weather() {
        use mandara_config::desktop_widgets::{DEPTH_CLOCK_ID, WidgetKind};
        let clock_with = |cfg: &mut ShellConfig, enabled: bool, date: bool| {
            let clock = cfg.desktop.widgets.items.iter_mut().find(|w| w.id == DEPTH_CLOCK_ID).unwrap();
            clock.enabled = enabled;
            let WidgetKind::Clock(c) = &mut clock.kind else { unreachable!() };
            (c.date, c.weather) = (date, true);
            mandara_config::desktop_widgets::sync_depth_clock(cfg);
        };
        let base = {
            let mut cfg = centred_clock();
            cfg.weather.enabled = true;
            cfg.take_plugin_places(mandara_config::WEATHER_PLUGIN);
            cfg.desktop.widgets.items.retain(|w| w.id == DEPTH_CLOCK_ID || !w.kind.uses_weather());
            clock_with(&mut cfg, false, true);
            assert!(!cfg.shows_weather());
            cfg
        };
        let set = |cfg: &mut ShellConfig, pointer: &str, value: bool| apply_with(cfg, "/wallpaper", &[(pointer.into(), serde_json::json!(value))], &ranges);
        let mut cfg = base.clone();
        assert!(set(&mut cfg, "/wallpaper/desktop_clock", true).unwrap_err().contains("weather"));
        assert_eq!(cfg, base, "nothing of a refused set lands");
        // The date line, on a clock already showing.
        let mut on = base.clone();
        clock_with(&mut on, true, false);
        assert!(on.wallpaper.desktop_clock && !on.shows_weather());
        assert!(set(&mut on, "/wallpaper/show_date", true).unwrap_err().contains("weather"));
        // Weather off, or the forecast already fetched for the bar: no new
        // requests, so the clock comes on.
        let mut off = base.clone();
        off.weather.enabled = false;
        assert!(set(&mut off, "/wallpaper/desktop_clock", true).is_ok());
        let mut fetched = base.clone();
        fetched.bar_mut().right.push(mandara_config::WEATHER_PLUGIN.into());
        assert!(set(&mut fetched, "/wallpaper/desktop_clock", true).is_ok());
    }

    /// What Studio hands the shell is checked again there: the plugin id,
    /// the scope and every pointer and value.
    #[test]
    fn remote_requests_are_checked_again() {
        let remote = |plugin: &str, scope: &str, request: Request| serde_json::to_string(&[Remote { plugin: plugin.into(), generation: 3, scope: scope.into(), request }]).unwrap();
        let set = Request::Set(vec![("/style/shadows".into(), serde_json::json!(false))]);
        assert_eq!(Remote::parse_list(&remote("moon", "/style", set.clone())).unwrap()[0].request, set);
        assert!(Remote::parse_list(&remote("../x", "/style", set.clone())).is_err());
        assert!(Remote::parse_list(&remote("moon", "/plugins", set.clone())).is_err());
        assert!(Remote::parse_list(&remote("moon", "/theme", set)).is_err(), "outside its scope");
        assert!(Remote::parse_list(&remote("moon", "/style", Request::Set(vec![("/style/shadows".into(), serde_json::json!("/etc/passwd"))]))).is_err());
        assert!(Remote::parse_list(&remote("moon", "/style", Request::Set(vec![("/style".into(), serde_json::json!({})), ("/style/shadows".into(), serde_json::json!(true))]))).is_err());
        assert!(Remote::parse_list(&remote("moon", "/style", Request::Get("/plugins/grants".into()))).is_err());
        assert!(Remote::parse_list("[]").is_err());
        assert!(Remote::parse_list(&format!("[{}]", "1,".repeat(MAX_REMOTE_BYTES))).is_err());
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
        // Every allowed setting can be read whole and passes every rule:
        // none holds a denied key or a path inside it.
        for allowed in PRESENTATION {
            let top = pattern(allowed)[0];
            assert!(SECTIONS.contains(&top), "{allowed}: section {top} is handled");
            // `*` is any bar, or any of grain's surfaces.
            let concrete = allowed.replace('*', if top == "bars" { mandara_config::bars::PRIMARY_ID } else { "studio" });
            assert!(unreachable(&concrete).is_none(), "{allowed} passes every rule: {:?}", unreachable(&concrete));
            read(&cfg, &concrete).unwrap_or_else(|e| panic!("{allowed}: {e}"));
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
            let by_list = PRESENTATION.iter().any(|allowed| segments(pointer).is_ok_and(|segs| inside(&segs, &pattern(allowed))));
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
