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
    "Jay doesn't let Mandara see workspaces, windows, the clipboard, the lock screen or displays yet. Run `mandara setup --compositor jay` for the lines to add.",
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
    match exec {
        Value::String(name) => is_mandara(name),
        Value::Array(words) => words.first().and_then(Value::as_str).is_some_and(is_mandara),
        Value::Table(exec) => {
            exec.get("prog").and_then(Value::as_str).is_some_and(is_mandara)
                || exec
                    .get("shell")
                    .and_then(Value::as_str)
                    .is_some_and(|line| line.split_whitespace().any(is_mandara))
        }
        _ => false,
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
}
