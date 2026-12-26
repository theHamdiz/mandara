//! Search and conflict labels are prepared once per scan, never per frame.

use gpui::SharedString;
use mandara_config::{
    compositor::{self, Keybind, Target},
    keybinds::{self, Binding},
};
use mandara_services::{keybinds::in_words, shortcuts::Session};

pub(super) struct Row {
    pub source: usize,
    pub binding: usize,
    pub chord: SharedString,
    pub action: SharedString,
    pub location: SharedString,
    pub clashes: bool,
    search: String,
}

/// What the shortcut does, action by action, each with its arguments.
fn actions(row: &Binding) -> Vec<String> {
    let mut actions: Vec<String> = Vec::new();
    for field in &row.fields {
        match field.label {
            "Action" => actions.push(field.value.clone()),
            "Argument" | "Arguments" if !field.value.is_empty() => match actions.last_mut() {
                Some(action) => {
                    action.push(' ');
                    action.push_str(&field.value);
                }
                None => actions.push(field.value.clone()),
            },
            _ => {}
        }
    }
    actions
}

fn clashes(
    target: Target,
    row: &Binding,
    primary_mod_is_alt: bool,
    own: &[String],
    qt: &[i32],
) -> bool {
    if target.speaks_sway() {
        return row
            .chord
            .as_ref()
            .is_some_and(|chord| own.binary_search(chord).is_ok());
    }
    if target == Target::KWin {
        return row
            .fields
            .iter()
            .filter(|field| field.label == "Shortcut")
            .filter_map(|field| keybinds::qt_sequence(&field.value).ok())
            .any(|keys| keys[0] != 0 && qt.binary_search(&keys[0]).is_ok());
    }
    if target == Target::Aqueous {
        return row
            .fields
            .iter()
            .filter(|field| field.label == "Shortcut")
            .filter_map(|field| keybinds::aqueous_chord(&field.value, primary_mod_is_alt))
            .any(|chord| own.binary_search(&chord).is_ok());
    }
    if let Some(chord) = &row.chord {
        return own.binary_search(chord).is_ok();
    }
    row.fields
        .iter()
        .filter(|field| field.label == "Shortcut")
        .filter_map(|field| {
            let value = &field.value;
            if value == "none" || value.contains([',', '\'', '"']) {
                return None;
            }
            keybinds::normalize(value)
        })
        .any(|chord| own.binary_search(&chord).is_ok())
}

pub(super) fn build(session: &Session, bindings: &[Keybind]) -> Vec<Row> {
    let mut own: Vec<_> = bindings
        .iter()
        .map(|bind| compositor::target_chord(session.target, bind))
        .collect();
    own.sort_unstable();
    own.dedup();
    let mut qt: Vec<_> = if session.target == Target::KWin {
        bindings.iter().filter_map(keybinds::qt_keybind).collect()
    } else {
        Vec::new()
    };
    qt.sort_unstable();
    qt.dedup();
    session
        .scan
        .sources
        .iter()
        .enumerate()
        .flat_map(|(source_index, source)| {
            let own = &own;
            let qt = &qt;
            source
                .bindings
                .iter()
                .enumerate()
                .map(move |(binding, row)| {
                    let chord: SharedString = row
                        .fields
                        .iter()
                        .find(|field| field.label == "Shortcut")
                        .map(|field| field.value.clone())
                        .or_else(|| row.chord.clone())
                        .unwrap_or_default()
                        .into();
                    let location: SharedString = format!(
                        "{}:{} · {}",
                        source
                            .file
                            .file_name()
                            .unwrap_or_default()
                            .to_string_lossy(),
                        row.line,
                        row.scope
                    )
                    .into();
                    let mut search =
                        format!("{} {}", source.file.display(), row.scope).to_lowercase();
                    for field in &row.fields {
                        search.push(' ');
                        search.push_str(&field.value.to_lowercase());
                    }
                    let action = in_words(&actions(row));
                    search.push(' ');
                    search.push_str(&action.to_lowercase());
                    Row {
                        source: source_index,
                        binding,
                        chord,
                        action: action.into(),
                        location,
                        clashes: clashes(session.target, row, session.primary_mod_is_alt, own, qt),
                        search,
                    }
                })
        })
        .collect()
}

pub(super) fn filter(rows: &[Row], query: &str) -> Vec<usize> {
    let terms: Vec<_> = query.split_whitespace().map(str::to_lowercase).collect();
    rows.iter()
        .enumerate()
        .filter(|(_, row)| terms.iter().all(|term| row.search.contains(term)))
        .map(|(index, _)| index)
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    use mandara_config::compositor::BindAction;

    #[test]
    fn commands_with_the_same_dispatcher_are_distinguishable_in_the_list() {
        let dir = tempfile::tempdir().unwrap();
        let file = dir.path().join("config.conf");
        std::fs::write(&file, "bind=SUPER,F1,spawn,foot --title=Terminal\nbind=SUPER,F2,spawn,helium https://example.org\n").unwrap();
        let session = Session {
            environment: Default::default(),
            target: Target::Mango,
            root: file.clone(),
            scan: keybinds::scan_from(Target::Mango, &file),
            primary_mod_is_alt: false,
        };
        let rows = build(&session, &[]);
        assert_eq!(rows[0].action.as_ref(), "Run foot --title=Terminal");
        assert_eq!(rows[1].action.as_ref(), "Run helium https://example.org");
        assert_eq!(filter(&rows, "helium"), [1]);
    }

    #[test]
    fn qt_alternatives_and_sequence_prefixes_compare_with_large_shell_binding_lists() {
        let directory = tempfile::tempdir().unwrap();
        let file = directory.path().join("kglobalshortcutsrc");
        let mut body = String::from("[kwin]\n");
        for (index, value) in [
            "Ctrl+,",
            "Ctrl++",
            "Ctrl+K, Ctrl+C",
            "Meta+Page Up",
            "Volume Up",
            "Meta+Z",
        ]
        .iter()
        .enumerate()
        {
            body.push_str(&format!(
                "Action{index}={},none,Keep label\n",
                keybinds::Encoding::KConfig.encode(value).unwrap()
            ));
        }
        std::fs::write(&file, body).unwrap();
        let session = Session {
            environment: Default::default(),
            target: Target::KWin,
            root: file.clone(),
            scan: keybinds::scan_from(Target::KWin, &file),
            primary_mod_is_alt: false,
        };
        let mut bindings =
            vec![Keybind::new(&["alt"], "F12", BindAction::Spawn("true".into())); 2048];
        for (mods, key) in [
            (&["ctrl"][..], ","),
            (&["ctrl"][..], "+"),
            (&["ctrl"][..], "K"),
            (&["super"][..], "Prior"),
            (&[][..], "XF86AudioRaiseVolume"),
        ] {
            bindings.push(Keybind::new(mods, key, BindAction::Spawn("true".into())));
        }
        let rows = build(&session, &bindings);
        assert_eq!(rows.len(), 6);
        assert!(rows[..5].iter().all(|row| row.clashes));
        assert!(!rows[5].clashes);
    }

    #[test]
    fn actions_are_shown_in_words_and_found_as_written_too() {
        let directory = tempfile::tempdir().unwrap();
        let file = directory.path().join("config.toml");
        std::fs::write(&file, "[shortcuts]\nalt-h = \"focus-left\"\nalt-x = [\"close\", \"pop-mode\"]\n").unwrap();
        let session = Session {
            environment: Default::default(),
            target: Target::Jay,
            root: file.clone(),
            scan: keybinds::scan_from(Target::Jay, &file),
            primary_mod_is_alt: false,
        };
        let rows = build(&session, &[]);
        assert_eq!(rows[0].action.as_ref(), "Focus left");
        assert_eq!(rows[1].action.as_ref(), "Close window; pop-mode");
        assert_eq!(filter(&rows, "focus-left"), [0]);
        assert_eq!(filter(&rows, "close window"), [1]);
    }

    #[test]
    fn each_action_keeps_its_own_argument_and_a_command_its_semicolons() {
        let directory = tempfile::tempdir().unwrap();
        for (target, text, want) in [
            (Target::Jay, "[shortcuts]\nalt-x = [\"close\", { type = \"exec\", exec = { shell = \"grim; close\" } }]\n", "Close window; Run grim; close"),
            (Target::Niri, "binds {\n    Mod+X { spawn \"sh\" \"-c\" \"grim; quit\"; }\n}\n", "Run grim; quit"),
            (Target::Mango, "bind=SUPER,x,spawn_shell,grim; close\n", "Run grim; close"),
            (Target::Hyprland, "bind = SUPER, X, dpms, on\n", "dpms on"),
            (Target::Hyprland, "bind = SUPER, X, dpms, off\n", "Turn the screens off"),
            (Target::Sway, "bindsym Mod4+x layout tabbed\n", "layout tabbed"),
            (Target::Scroll, "bindsym Mod4+x cycle_size h next\n", "cycle_size h next"),
        ] {
            let file = directory.path().join("config");
            std::fs::write(&file, text).unwrap();
            let session = Session {
                environment: Default::default(),
                target,
                root: file.clone(),
                scan: keybinds::scan_from(target, &file),
                primary_mod_is_alt: false,
            };
            let rows = build(&session, &[]);
            assert_eq!(rows.len(), 1, "{:?}", session.scan);
            assert_eq!(rows[0].action.as_ref(), want, "{text}");
        }
    }

    #[test]
    fn multiple_actions_keep_their_order_and_remain_searchable() {
        let directory = tempfile::tempdir().unwrap();
        let file = directory.path().join("rc.xml");
        std::fs::write(&file, "<labwc_config><keyboard><keybind key=\"W-q\"><action name=\"Focus\"/><action name=\"Raise\"/></keybind></keyboard></labwc_config>").unwrap();
        let session = Session {
            environment: Default::default(),
            target: Target::Labwc,
            root: file.clone(),
            scan: keybinds::scan_from(Target::Labwc, &file),
            primary_mod_is_alt: false,
        };
        let rows = build(&session, &[]);
        assert_eq!(rows[0].action.as_ref(), "Focus; Raise");
        assert_eq!(filter(&rows, "raise focus"), [0]);
    }

    #[test]
    fn search_keeps_duplicate_rows_and_alternate_chords_report_shell_conflicts() {
        let dir = tempfile::tempdir().unwrap();
        let file = dir.path().join("wm.toml");
        std::fs::write(&file, "[keybinds]\ncycle_focus=['Super+Tab','Alt+Tab']\n[keybinds.custom]\n'Super+Q'='close'\n").unwrap();
        let session = Session {
            environment: Default::default(),
            primary_mod_is_alt: false,
            target: Target::Aqueous,
            root: file.clone(),
            scan: keybinds::scan_from(Target::Aqueous, &file),
        };
        let rows = build(
            &session,
            &[Keybind::new(
                &["alt"],
                "Tab",
                BindAction::Spawn("true".into()),
            )],
        );
        assert_eq!(rows.len(), 2);
        assert!(rows[0].clashes && !rows[1].clashes);
        assert_eq!(filter(&rows, "WM.toml CYCLE"), [0]);
        assert_eq!(filter(&rows, "close"), [1]);
        assert_eq!(filter(&rows, ""), [0, 1]);
        let mut session = session;
        session.primary_mod_is_alt = true;
        let rows = build(
            &session,
            &[Keybind::new(
                &["alt"],
                "Tab",
                BindAction::Spawn("true".into()),
            )],
        );
        assert!(rows[0].clashes);
    }
}
