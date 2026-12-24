//! Jay (<https://github.com/mahkoh/jay>) and what its config decides for
//! Mandara: whether the shell starts with it, and which Wayland protocols
//! it may use.
//!
//! Jay gives an ordinary program only `zwlr_layer_shell_v1`. Workspaces,
//! windows, the clipboard, the session lock, idle, screenshots, night light
//! and displays each need a capability, granted by a `[[clients]]` rule in
//! `~/.config/jay/config.toml`. Only the opt-in Jay template under App
//! themes writes to that file, and only its colours; Mandara never goes
//! around the rule (Jay's second, privileged socket is only used when the
//! person starts Mandara on it): `mandara setup` and Studio show the lines
//! to add.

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
    format!("[[{CLIENTS}]]\nmatch.comm = \"mandara\"\ncapabilities = [\n{}]\n", capability_lines())
}

fn capability_lines() -> String {
    CAPABILITIES.map(|name| format!("    \"{name}\",\n")).concat()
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

const BAR: &str = "show-bar";
const CLIENTS: &str = "clients";

/// Lines for a person's Jay config, and where they go. TOML takes a setting
/// once and in one notation: a second one, or a `[[list]]` block next to an
/// inline list, makes Jay turn the whole config down.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Lines {
    /// A setting the config doesn't have, above its first section.
    New(String),
    /// The whole setting, in place of the one that is there.
    Instead(String),
    /// The first entry of the inline list that is there.
    Entry(String),
    /// A block at the end of the file.
    End(String),
}

/// Why Jay can't read `text` at all, when it can't.
pub fn unreadable(text: &str) -> Option<String> {
    let err = toml_edit::Document::parse(text).err()?;
    Some(err.to_string().trim_end().to_owned())
}

/// What hides Jay's own bar, shown next to Mandara's unless told otherwise.
pub fn hide_bar(text: &str) -> Option<Lines> {
    let config = toml::from_str::<toml::Table>(text).ok()?;
    match config.get(BAR) {
        None => Some(Lines::New(HIDE_BAR.into())),
        Some(shown) if shown.as_bool() == Some(false) => None,
        Some(_) => Some(Lines::Instead(HIDE_BAR.into())),
    }
}

/// What starts Mandara (`mandara`: its program), when nothing does yet.
pub fn start(text: &str, mandara: &str) -> Option<Lines> {
    use toml_edit::Item;
    let config = toml_edit::Document::parse(text).ok()?;
    if starts_mandara(text) {
        return None;
    }
    let entry = start_entry(mandara);
    Some(match config.get(START_LIST) {
        None | Some(Item::None) => Lines::New(format!("{START_LIST} = [ {entry} ]")),
        Some(Item::Value(list)) if list.is_array() => Lines::Entry(format!("{entry},")),
        Some(Item::ArrayOfTables(_)) => Lines::End(format!(
            "[[{START_LIST}]]\ntype = \"exec\"\nexec = {}\n",
            crate::compositor::toml_str(mandara)
        )),
        Some(one) => Lines::Instead(format!("{START_LIST} = [ {}, {entry} ]", inline(one)?)),
    })
}

/// What lets Mandara see workspaces and windows, when the config doesn't.
pub fn grant(text: &str) -> Option<Lines> {
    use toml_edit::Item;
    let config = toml_edit::Document::parse(text).ok()?;
    if access(text) == Access::Full {
        return None;
    }
    let entry = || format!("{{ match = {{ comm = \"mandara\" }}, capabilities = [\n{}] }}", capability_lines());
    Some(match config.get(CLIENTS) {
        None | Some(Item::None | Item::ArrayOfTables(_)) => Lines::End(client_rule()),
        Some(Item::Value(list)) if list.is_array() => Lines::Entry(format!("{},", entry())),
        // Jay ignores a rule outside a list: it gets the one it was meant to be.
        Some(one) => match inline(one).filter(|_| one.is_table_like()) {
            Some(rule) => Lines::Instead(format!("{CLIENTS} = [ {rule}, {} ]", entry())),
            None => Lines::Instead(format!("{CLIENTS} = [ {} ]", entry())),
        },
    })
}

/// A setting's value on one line, in whatever notation it was written.
fn inline(item: &toml_edit::Item) -> Option<String> {
    let mut value = item.clone().into_value().ok()?;
    plain(&mut value);
    Some(value.to_string())
}

/// Drops the spaces and comments kept around a value and those in it.
fn plain(value: &mut toml_edit::Value) {
    use toml_edit::Value;
    value.decor_mut().clear();
    match value {
        Value::Array(list) => {
            list.set_trailing("");
            for (index, value) in list.iter_mut().enumerate() {
                plain(value);
                if index > 0 {
                    value.decor_mut().set_prefix(" ");
                }
            }
        }
        Value::InlineTable(table) => {
            // Written again from its values: a table of dotted keys has no
            // braces of its own.
            let mut whole = toml_edit::InlineTable::new();
            for (key, value) in table.iter() {
                let mut value = value.clone();
                plain(&mut value);
                whole.insert(key, value);
            }
            *table = whole;
        }
        _ => {}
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

/// What one `chord = action` entry of `[shortcuts]` does, one after the
/// other, as `show-workspace 3` or `spawn foot`.
pub fn bound_actions(entry: &str) -> Option<Vec<String>> {
    let entry = toml_edit::Document::parse(entry).ok()?;
    let (_, item) = entry.iter().next()?;
    item.as_value().map(|value| crate::keybinds::jay_actions(value).into_iter().map(|(action, _)| action).collect())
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
pub(crate) mod tests {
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
        assert_eq!(hide_bar(stock), Some(Lines::New(HIDE_BAR.into())));
        assert_eq!(started_twice(stock), ["mako", "wl-tray-bridge"]);
        let done = format!("{HIDE_BAR}\non-graphics-initialized = [{}]\n", start_entry("mandara"));
        assert_eq!(hide_bar(&done), None);
        assert!(started_twice(&done).is_empty());
        let other = "on-startup = { type = \"exec\", exec = { shell = \"/usr/bin/dunst -v\" } }\n";
        assert_eq!(started_twice(other), ["dunst"]);
    }

    /// Does to `text` what the hint asks a person to do with `setting`.
    fn follow(text: &str, setting: &str, lines: Lines) -> String {
        match lines {
            Lines::New(new) => format!("{new}\n{text}"),
            Lines::End(block) => format!("{text}\n{block}"),
            Lines::Entry(entry) => {
                let (before, after) = text.split_once(&format!("{setting} = [")).expect("an inline list");
                format!("{before}{setting} = [\n{entry}{after}")
            }
            Lines::Instead(new) => {
                let mut left: toml_edit::DocumentMut = text.parse().unwrap();
                assert!(left.remove(setting).is_some(), "nothing to replace in {text}");
                format!("{new}\n{left}")
            }
        }
    }

    /// `text` after its owner followed every hint, one after the other.
    pub(crate) fn follow_all(text: &str) -> String {
        let mut text = text.to_string();
        if let Some(lines) = grant(&text) {
            text = follow(&text, CLIENTS, lines);
        }
        if let Some(lines) = start(&text, "/usr/bin/mandara") {
            text = follow(&text, START_LIST, lines);
        }
        if let Some(lines) = hide_bar(&text) {
            text = follow(&text, BAR, lines);
        }
        text
    }

    const REST: &str = "[shortcuts]\nalt-q = \"quit\"\n";

    /// However the config already starts something, following the hint leaves
    /// one that parses, starts Mandara and still starts the rest.
    #[test]
    fn the_start_hint_fits_every_way_to_write_the_setting() {
        let foot = "{ type = \"exec\", exec = \"foot\" }";
        for (text, others) in [
            (String::new(), 0),
            ("on-graphics-initialized = []\n".into(), 0),
            (format!("on-graphics-initialized = [{foot}]\n"), 1),
            (format!("on-graphics-initialized = [\n  {foot}, # mine\n  {foot}\n]\n"), 2),
            ("on-graphics-initialized = \"quit\" # mine\n".into(), 1),
            (format!("on-graphics-initialized = {foot}\n"), 1),
            ("on-graphics-initialized.type = \"exec\"\non-graphics-initialized.exec = \"foot\"\n".into(), 1),
            ("on-graphics-initialized.type = \"exec\"\non-graphics-initialized.exec.prog = \"foot\"\n".into(), 1),
            ("[on-graphics-initialized]\ntype = \"exec\" # mine\nexec = \"foot\"\n".into(), 1),
            ("[on-graphics-initialized]\ntype = \"exec\"\n[on-graphics-initialized.exec]\nprog = \"foot\"\nargs = [ \"-e\", # mine\n \"vi\" ]\n".into(), 1),
            ("[[on-graphics-initialized]]\ntype = \"exec\"\nexec = \"foot\"\n".into(), 1),
            ("[[on-graphics-initialized]]\ntype = \"exec\"\nexec = \"foot\"\n[[on-graphics-initialized]]\ntype = \"exec\"\nexec = \"mako\"\n".into(), 2),
        ] {
            let text = format!("{text}{REST}");
            let lines = start(&text, "/opt/my \"apps\"/mandara").unwrap();
            let done = follow(&text, START_LIST, lines);
            let config: toml::Table = toml::from_str(&done).unwrap_or_else(|err| panic!("{err}\n{done}"));
            assert_eq!(config[START_LIST].as_array().map(Vec::len), Some(others + 1), "{done}");
            assert!(starts_mandara(&done) && config.contains_key("shortcuts"), "{done}");
            let before: toml::Table = toml::from_str(&text).unwrap();
            for exec in before.get(START_LIST).into_iter().flat_map(execs) {
                assert!(execs(&config[START_LIST]).any(|kept| kept == exec), "{exec} is gone: {done}");
            }
            assert_eq!(start(&done, "/usr/bin/mandara"), None, "nothing is left to say");
        }
    }

    #[test]
    fn the_bar_hint_never_adds_a_second_line() {
        for text in ["", "show-bar = true\n", "show-bar = \"yes\"\n"] {
            let text = format!("{text}{REST}");
            let done = follow(&text, BAR, hide_bar(&text).unwrap());
            let config: toml::Table = toml::from_str(&done).unwrap_or_else(|err| panic!("{err}\n{done}"));
            assert_eq!(config[BAR].as_bool(), Some(false));
            assert_eq!(hide_bar(&done), None);
        }
    }

    #[test]
    fn the_rule_fits_every_way_to_write_the_client_rules() {
        let other = "{ match.comm = \"foot\", capabilities = \"all\" }";
        for (text, others) in [
            (String::new(), 0),
            ("clients = []\n".into(), 0),
            (format!("clients = [{other}]\n"), 1),
            (format!("clients = [\n  {other}\n]\n"), 1),
            ("clients = \"foot\"\n".into(), 0),
            (format!("clients = {other}\n"), 1),
            ("clients.match.comm = \"foot\"\nclients.capabilities = \"all\"\n".into(), 1),
            ("[clients]\nmatch.comm = \"foot\" # mine\ncapabilities = \"all\"\n".into(), 1),
            ("[[clients]]\nmatch.comm = \"foot\"\ncapabilities = \"all\"\n".into(), 1),
            ("[[clients]]\nmatch.comm = \"mandara\"\ncapabilities = \"layer-shell\"\n".into(), 1),
        ] {
            let text = format!("{text}{REST}");
            let done = follow(&text, CLIENTS, grant(&text).unwrap());
            let config: toml::Table = toml::from_str(&done).unwrap_or_else(|err| panic!("{err}\n{done}"));
            assert_eq!(config[CLIENTS].as_array().map(Vec::len), Some(others + 1), "{done}");
            assert_eq!(access(&done), Access::Full, "{done}");
            assert!(config.contains_key("shortcuts"));
            assert_eq!(grant(&done), None);
        }
    }

    #[test]
    fn a_config_jay_cannot_read_gets_no_lines_but_the_reason() {
        let twice = "show-bar = true\nshow-bar = false\n";
        assert!(unreadable(twice).unwrap().contains("duplicate key"), "{:?}", unreadable(twice));
        assert_eq!((start(twice, "mandara"), hide_bar(twice), grant(twice)), (None, None, None));
        assert_eq!(unreadable(REST), None);
    }
}
