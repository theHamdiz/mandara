//! Jay (<https://github.com/mahkoh/jay>) and what its config decides for
//! Mandara: whether the shell starts with it, and which Wayland protocols
//! it may use.
//!
//! Jay gives an ordinary program only `zwlr_layer_shell_v1`. Workspaces,
//! windows, the clipboard, the session lock, idle, screenshots, night light
//! and displays each need a capability, granted by a `[[clients]]` rule in
//! `~/.config/jay/config.toml`. Mandara never edits that file and never
//! goes around the rule (Jay's second, privileged socket is only used when
//! the person starts Mandara on it): `mandara setup` and Studio show the
//! lines to add.

use toml::Value;

/// The capabilities Mandara's services use, as Jay's `[[clients]]` rules
/// spell them. A matching rule replaces Jay's defaults, so `layer-shell`
/// is part of the list.
pub const CAPABILITIES: [&str; 12] = [
    "layer-shell",
    "workspace-manager",
    "foreign-toplevel-list",
    "foreign-toplevel-manager",
    "data-control",
    "virtual-keyboard",
    "idle-notifier",
    "session-lock",
    "screencopy",
    "gamma-control-manager",
    "head-manager",
    "virtual-pointer",
];

/// Shown while Jay keeps its workspaces and windows from Mandara.
pub const NO_ACCESS: &str = mandara_i18n::tk(
    "Jay doesn't let Mandara see workspaces, windows, the clipboard, the lock screen or displays yet. Run “mandara setup --compositor jay” for the lines to add.",
);

/// What a Jay config lets Mandara use.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Access {
    /// No rule and no privileged start: `layer-shell` only.
    None,
    /// A rule that leaves some of [`CAPABILITIES`] out.
    Missing(Vec<&'static str>),
    Full,
}

/// The `[[clients]]` rule that lets a program named `mandara`, and nothing
/// started from it, use [`CAPABILITIES`].
pub fn client_rule() -> String {
    let mut rule = String::from("[[clients]]\nmatch.comm = \"mandara\"\ncapabilities = [\n");
    for name in CAPABILITIES {
        rule.push_str("    \"");
        rule.push_str(name);
        rule.push_str("\",\n");
    }
    rule.push_str("]\n");
    rule
}

/// The entry for `on-graphics-initialized` that starts Mandara.
pub fn start_entry(mandara: &str) -> String {
    format!(
        "{{ type = \"exec\", exec = {} }}",
        crate::compositor::toml_str(mandara)
    )
}

/// The top-level line that hides Jay's own bar, shown unless told otherwise.
pub const HIDE_BAR: &str = "show-bar = false";
const START_LIST: &str = "on-graphics-initialized";

/// Whether Jay shows its own bar next to Mandara's.
pub fn shows_bar(text: &str) -> bool {
    toml::from_str::<toml::Table>(text)
        .is_ok_and(|config| config.get("show-bar").and_then(Value::as_bool) != Some(false))
}

/// The whole `on-graphics-initialized` setting with Mandara in it, for a
/// config that has none, or one action there and no list. `None`: there is a
/// list, and [`start_entry`] is all it needs.
pub fn start_list(text: &str, mandara: &str) -> Option<String> {
    let config = toml_edit::Document::parse(text).ok()?;
    let entry = start_entry(mandara);
    match config.get(START_LIST).and_then(toml_edit::Item::as_value) {
        Some(value) if value.is_array() => None,
        Some(value) => Some(format!("{START_LIST} = [ {}, {entry} ]", value.to_string().trim())),
        None => Some(format!("{START_LIST} = [ {entry} ]")),
    }
}

/// Programs Jay starts that do what Mandara does: Jay's default config
/// starts a notification daemon and a tray of its own.
pub fn started_twice(text: &str) -> Vec<String> {
    let Ok(config) = toml::from_str::<toml::Table>(text) else {
        return Vec::new();
    };
    let mut found = Vec::new();
    for exec in [START_LIST, "on-startup"].iter().filter_map(|hook| config.get(*hook)).flat_map(execs) {
        let Some(program) = program(exec) else { continue };
        let name = program.rsplit('/').next().unwrap_or(program);
        let known = name == "wl-tray-bridge"
            || crate::conflicts::KNOWN.iter().any(|(known, role)| *known == name && role.is_conflict());
        if known && !found.iter().any(|seen| seen == name) {
            found.push(name.to_string());
        }
    }
    found
}

/// Whether one of Jay's start-up actions runs Mandara.
pub fn starts_mandara(text: &str) -> bool {
    let Ok(config) = toml::from_str::<toml::Table>(text) else {
        return false;
    };
    ["on-graphics-initialized", "on-startup"]
        .iter()
        .filter_map(|hook| config.get(*hook))
        .any(|action| execs(action).any(names_mandara))
}

/// What one `chord = action` entry of `[shortcuts]` does, as
/// `show-workspace 3` or `spawn foot`.
pub fn bound_action(entry: &str) -> Option<String> {
    let entry = toml_edit::Document::parse(entry).ok()?;
    let (_, item) = entry.iter().next()?;
    item.as_value().map(crate::keybinds::jay_action)
}

/// What `text` grants Mandara: by the `[[clients]]` rules naming it, or by
/// starting it on Jay's privileged socket.
pub fn access(text: &str) -> Access {
    let Ok(config) = toml::from_str::<toml::Table>(text) else {
        return Access::None;
    };
    let privileged = ["on-graphics-initialized", "on-startup"]
        .iter()
        .filter_map(|hook| config.get(*hook))
        .flat_map(execs)
        .any(|exec| {
            names_mandara(exec) && exec.get("privileged").and_then(Value::as_bool) == Some(true)
        });
    if privileged {
        return Access::Full;
    }
    // Jay adds up the capabilities of every rule that matches.
    let mut granted: Vec<&str> = Vec::new();
    for rule in config.get("clients").and_then(Value::as_array).into_iter().flatten() {
        let named = rule.get("match").and_then(Value::as_table).is_some_and(|by| {
            ["comm", "exe", "tag"]
                .iter()
                .filter_map(|key| by.get(*key).and_then(Value::as_str))
                .any(is_mandara)
        });
        match rule.get("capabilities").filter(|_| named) {
            Some(Value::String(name)) => granted.push(name),
            Some(Value::Array(names)) => granted.extend(names.iter().filter_map(Value::as_str)),
            _ => {}
        }
    }
    if granted.is_empty() {
        return Access::None;
    }
    let missing: Vec<&'static str> = CAPABILITIES
        .into_iter()
        .filter(|name| !granted.contains(name) && !granted.contains(&"all"))
        .collect();
    if missing.is_empty() { Access::Full } else { Access::Missing(missing) }
}

fn is_mandara(word: &str) -> bool {
    word == "mandara" || word.ends_with("/mandara")
}

/// The `exec` values of an action, or of every action of a list.
fn execs(action: &Value) -> Box<dyn Iterator<Item = &Value> + '_> {
    match action {
        Value::Array(actions) => Box::new(actions.iter().flat_map(execs)),
        Value::Table(action) => Box::new(action.get("exec").into_iter()),
        _ => Box::new(std::iter::empty()),
    }
}

/// Whether an `exec` (a program, an argument list, or a table with `prog`
/// or `shell`) runs Mandara.
fn names_mandara(exec: &Value) -> bool {
    program(exec).is_some_and(is_mandara)
        || exec.get("shell").and_then(Value::as_str).is_some_and(|line| line.split_whitespace().any(is_mandara))
}

/// The program an `exec` value runs; of a shell line, its first word.
fn program(exec: &Value) -> Option<&str> {
    match exec {
        Value::String(name) => Some(name),
        Value::Array(words) => words.first()?.as_str(),
        Value::Table(exec) => exec
            .get("prog")
            .and_then(Value::as_str)
            .or_else(|| exec.get("shell")?.as_str()?.split_whitespace().next()),
        _ => None,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_install_guide_shows_the_same_rule() {
        let guide = include_str!("../../../docs/install.md");
        assert!(guide.contains(&client_rule()));
    }

    #[test]
    fn the_rule_and_the_start_entry_are_the_toml_they_claim_to_be() {
        let rule: toml::Table = toml::from_str(&client_rule()).unwrap();
        let clients = rule["clients"].as_array().unwrap();
        assert_eq!(clients.len(), 1);
        assert_eq!(clients[0]["match"]["comm"].as_str(), Some("mandara"));
        let granted: Vec<&str> = clients[0]["capabilities"]
            .as_array()
            .unwrap()
            .iter()
            .filter_map(Value::as_str)
            .collect();
        assert_eq!(granted, CAPABILITIES);
        assert!(granted.contains(&"layer-shell"), "a rule replaces Jay's defaults");

        let config = format!(
            "on-graphics-initialized = [{}]\n{}",
            start_entry("/opt/my \"apps\"/mandara"),
            client_rule()
        );
        assert!(starts_mandara(&config));
        assert_eq!(access(&config), Access::Full);
    }

    #[test]
    fn access_follows_the_rule_or_the_privileged_start() {
        assert_eq!(access(""), Access::None);
        assert_eq!(access("on-graphics-initialized = { type = 'exec', exec = 'mandara' }\n"), Access::None);
        assert_eq!(access("[[clients]]\nmatch.comm = 'waybar'\ncapabilities = 'all'\n"), Access::None);
        assert_eq!(
            access("on-graphics-initialized = { type = 'exec', exec = { prog = 'mandara', privileged = true } }\n"),
            Access::Full
        );
        assert_eq!(access("[[clients]]\nmatch.exe = '/usr/bin/mandara'\ncapabilities = 'all'\n"), Access::Full);
        let Access::Missing(missing) =
            access("[[clients]]\nmatch.comm = 'mandara'\ncapabilities = ['layer-shell', 'workspace-manager']\n")
        else {
            panic!("a short rule is a partial grant");
        };
        assert_eq!(missing.len(), CAPABILITIES.len() - 2);
        assert!(!missing.contains(&"workspace-manager"));
    }

    /// Jay adds up what every matching rule grants.
    #[test]
    fn several_rules_for_mandara_add_up() {
        let (first, rest) = CAPABILITIES.split_at(3);
        let both = format!(
            "[[clients]]\nmatch.comm = 'mandara'\n[[clients]]\nmatch.comm = 'mandara'\ncapabilities = {first:?}\n[[clients]]\nmatch.comm = 'waybar'\ncapabilities = 'all'\n[[clients]]\nmatch.exe = '/usr/bin/mandara'\ncapabilities = {rest:?}\n"
        );
        assert_eq!(access(&both), Access::Full);
        let one = "[[clients]]\nmatch.comm = 'mandara'\ncapabilities = 'layer-shell'\n";
        let two = format!("{one}[[clients]]\nmatch.tag = 'mandara'\ncapabilities = 'screencopy'\n");
        let Access::Missing(missing) = access(&two) else { panic!("{:?}", access(&two)) };
        assert_eq!(missing.len(), CAPABILITIES.len() - 2);
        assert!(!missing.contains(&"layer-shell") && !missing.contains(&"screencopy"));
        assert_eq!(access(&format!("{one}[[clients]]\nmatch.comm = 'mandara'\ncapabilities = 'all'\n")), Access::Full);
        assert_eq!(access("[[clients]]\nmatch.comm = 'mandara'\n"), Access::None, "a rule that grants nothing leaves Jay's defaults");
    }

    #[test]
    fn every_way_to_start_mandara_is_recognised() {
        for exec in [
            "'mandara'",
            "['/usr/bin/mandara', '--verbose']",
            "{ prog = '/usr/bin/mandara', privileged = true }",
            "{ shell = 'sleep 1; exec mandara' }",
        ] {
            let one = format!("on-graphics-initialized = {{ type = 'exec', exec = {exec} }}\n");
            assert!(starts_mandara(&one), "{one}");
            let many = format!(
                "on-graphics-initialized = [{{ type = 'exec', exec = 'mako' }}, {{ type = 'exec', exec = {exec} }}]\n"
            );
            assert!(starts_mandara(&many), "{many}");
        }
        for text in [
            "",
            "on-graphics-initialized = 'quit'\n",
            "on-graphics-initialized = { type = 'exec', exec = 'mandarax' }\n",
            // A shortcut is not a start-up action.
            "[shortcuts]\nalt-m = { type = 'exec', exec = 'mandara' }\n",
            "not toml [",
        ] {
            assert!(!starts_mandara(text), "{text}");
        }
    }

    /// A newcomer's config, as `jay config init` writes it.
    #[test]
    fn what_jay_shows_and_starts_next_to_mandara_is_found() {
        let stock = "on-graphics-initialized = [\n    { type = \"exec\", exec = \"mako\" },\n    { type = \"exec\", exec = \"wl-tray-bridge\" },\n]\n";
        assert!(shows_bar(stock));
        assert_eq!(started_twice(stock), ["mako", "wl-tray-bridge"]);
        assert_eq!(start_list(stock, "mandara"), None, "it has a list");
        let done = format!("{HIDE_BAR}\non-graphics-initialized = [{}]\n", start_entry("mandara"));
        assert!(!shows_bar(&done));
        assert!(started_twice(&done).is_empty());
        let other = "on-startup = { type = \"exec\", exec = { shell = \"/usr/bin/dunst -v\" } }\n";
        assert_eq!(started_twice(other), ["dunst"]);
    }

    #[test]
    fn a_config_without_a_start_list_gets_the_whole_setting() {
        for text in ["", "on-graphics-initialized = \"quit\"\n", "on-graphics-initialized = { type = \"exec\", exec = \"foot\" }\n"] {
            let list = start_list(text, "/usr/bin/mandara").unwrap();
            assert!(starts_mandara(&list), "{list}");
            let actions = toml::from_str::<toml::Table>(&list).unwrap()["on-graphics-initialized"].as_array().unwrap().len();
            assert_eq!(actions, if text.is_empty() { 1 } else { 2 }, "what was there stays: {list}");
        }
    }
}
