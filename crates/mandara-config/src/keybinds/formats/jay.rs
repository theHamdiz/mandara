//! Jay's `[shortcuts]` (and those of its input `[modes]`): `alt-shift-q`
//! chords bound to a simple action, an action table or a list of either.

use anyhow::{Context as _, Result};
use mandara_i18n::tk;
use toml_edit::{Document, Item, TableLike, Value};

use crate::keybinds::{Binding, Encoding, MAX_FIELDS, ShortcutFormat, field, line, normalize};

/// Nothing can ask Jay to reload its config: an edited line would sit
/// unused until the person's own shortcut, unless `auto-reload` is on.
const ELSEWHERE: &str = tk(
    "Mandara can't ask Jay to reload its settings. Edit this binding in ~/.config/jay/config.toml.",
);

pub(super) struct Jay;

impl ShortcutFormat for Jay {
    fn parse(&self, source: &str) -> Result<Vec<Binding>> {
        let document = Document::parse(source)?;
        let mut out = Vec::new();
        if let Some(table) = document.get("shortcuts").and_then(Item::as_table_like) {
            read(source, table, "shortcuts", &mut out)?;
        }
        if let Some(modes) = document.get("modes").and_then(Item::as_table_like) {
            for (name, mode) in modes.iter() {
                if let Some(table) = mode
                    .as_table_like()
                    .and_then(|mode| mode.get("shortcuts"))
                    .and_then(Item::as_table_like)
                {
                    read(source, table, &format!("modes.{name}.shortcuts"), &mut out)?;
                }
            }
        }
        Ok(out)
    }
}

fn read(source: &str, table: &dyn TableLike, scope: &str, out: &mut Vec<Binding>) -> Result<()> {
    for (key, item) in table.iter() {
        let Some(value) = item.as_value() else {
            continue;
        };
        let key_span = table
            .key(key)
            .and_then(|key| key.span())
            .context("shortcut key has no source span")?;
        let line = line(source, key_span.start);
        let mut fields = vec![field(tk("Shortcut"), key, key_span, Encoding::TomlString)];
        for (action, span) in actions(value).into_iter().take(MAX_FIELDS - 1) {
            let span = span.context("shortcut value has no source span")?;
            fields.push(field(tk("Action"), action, span, Encoding::TomlString));
        }
        out.push(Binding { line, scope: scope.to_owned(), chord: chord(key), fields, read_only: Some(ELSEWHERE) });
    }
    Ok(())
}

/// `alt-shift-q` in the normalized spelling every compositor shares, `None`
/// for modifiers it has no word for.
pub(crate) fn chord(keys: &str) -> Option<String> {
    // `release` picks the moment, and the lock states aren't held down.
    let parts: Vec<&str> = keys
        .split('-')
        .filter(|part| !matches!(*part, "release" | "lock" | "caps" | "num" | "mod2"))
        .collect();
    normalize(&parts.join("+"))
}

/// The actions of a shortcut, those of a list one by one, with their place.
pub(crate) fn actions(value: &Value) -> Vec<(String, Option<std::ops::Range<usize>>)> {
    match value {
        Value::Array(list) => list.iter().flat_map(actions).collect(),
        one => vec![(action(one), one.span())],
    }
}

/// An action in words: its name, what it runs, or its name with the values
/// it takes (`show-workspace 3`).
fn action(value: &Value) -> String {
    let words = |value: &Value| match value {
        Value::Array(list) => list
            .iter()
            .filter_map(Value::as_str)
            .collect::<Vec<_>>()
            .join(" "),
        Value::String(text) => text.value().clone(),
        Value::InlineTable(exec) => ["prog", "shell"]
            .iter()
            .filter_map(|key| exec.get(key).and_then(Value::as_str))
            .chain(
                exec.get("args")
                    .and_then(Value::as_array)
                    .into_iter()
                    .flat_map(|args| args.iter().filter_map(Value::as_str)),
            )
            .collect::<Vec<_>>()
            .join(" "),
        other => other.to_string().trim().to_owned(),
    };
    match value {
        Value::InlineTable(table) => {
            let kind = table.get("type").and_then(Value::as_str).unwrap_or_default();
            if let Some(exec) = table.get("exec") {
                return format!("spawn {}", words(exec));
            }
            std::iter::once(kind.to_owned())
                .chain(
                    table
                        .iter()
                        .filter(|(key, _)| *key != "type")
                        .map(|(_, value)| words(value)),
                )
                .collect::<Vec<_>>()
                .join(" ")
        }
        other => words(other),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const CONFIG: &str = "# mine\n[shortcuts]\nalt-shift-q = \"quit\" # keep\nlogo-Return = { type = \"exec\", exec = \"foot\" }\nlogo-e = { type = \"exec\", exec = { prog = \"foot\", args = [\"-e\", \"vi\"] } }\nalt-F3 = { type = \"show-workspace\", name = \"3\" }\nrelease-ctrl-x = [\"close\", { type = \"move-to-workspace\", name = \"2\" }]\n[modes.resize.shortcuts]\nEscape = \"pop-mode\"\n";

    #[test]
    fn shortcuts_and_modes_are_listed_with_their_place_chord_and_action() {
        let rows = Jay.parse(CONFIG).unwrap();
        let seen: Vec<(usize, &str, Option<&str>, String)> = rows
            .iter()
            .map(|row| (row.line, row.scope.as_str(), row.chord.as_deref(), row.fields[1..].iter().map(|f| f.value.as_str()).collect::<Vec<_>>().join(" | ")))
            .collect();
        let seen: Vec<_> = seen.iter().map(|(line, scope, chord, actions)| (*line, *scope, *chord, actions.as_str())).collect();
        assert_eq!(
            seen,
            [
                (3, "shortcuts", Some("alt+shift+q"), "quit"),
                (4, "shortcuts", Some("super+return"), "spawn foot"),
                (5, "shortcuts", Some("super+e"), "spawn foot -e vi"),
                (6, "shortcuts", Some("alt+f3"), "show-workspace 3"),
                (7, "shortcuts", Some("ctrl+x"), "close | move-to-workspace 2"),
                (9, "modes.resize.shortcuts", Some("escape"), "pop-mode"),
            ]
        );
        assert!(rows.iter().all(|row| row.read_only == Some(ELSEWHERE)));
        assert_eq!(&CONFIG[rows[0].fields[0].range.clone()], "alt-shift-q");
    }

    #[test]
    fn a_config_without_shortcuts_lists_nothing_and_a_broken_one_is_an_error() {
        assert!(Jay.parse("show-bar = false\n").unwrap().is_empty());
        assert!(Jay.parse("[shortcuts\n").is_err());
    }
}
