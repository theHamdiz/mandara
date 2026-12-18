//! Inherited bindings stay in the installed catalog; edits create user overrides.

use super::{Saved, Session, Undo, transaction};
use anyhow::{Result, ensure};
use mandara_config::{
    compositor::Target,
    doctor::theme::{self, FileEdit},
    keybinds::{self, TextUndo},
};
use mandara_theme::templates::WriteLock;
use std::path::{Path, PathBuf};

pub(super) fn load(root: PathBuf) -> Session {
    let mut scan = if root.exists() {
        keybinds::scan_from(Target::Cosmic, &root)
    } else {
        Default::default()
    };
    if let Some(defaults) = defaults_path(&root) {
        let custom: std::collections::BTreeSet<_> = scan
            .sources
            .iter()
            .flat_map(|source| &source.bindings)
            .filter_map(|row| keybinds::cosmic::identity(row).ok())
            .collect();
        let inherited = keybinds::scan_from(Target::Cosmic, &defaults);
        scan.errors.extend(inherited.errors);
        for mut source in inherited.sources {
            for row in &mut source.bindings {
                row.scope = "defaults".into();
                if keybinds::cosmic::identity(row).is_ok_and(|key| custom.contains(&key)) {
                    row.read_only = Some(mandara_i18n::tk(
                        "A custom shortcut overrides this default. Edit the custom shortcut instead.",
                    ));
                }
            }
            if scan
                .sources
                .iter()
                .map(|source| source.bindings.len())
                .sum::<usize>()
                + source.bindings.len()
                > keybinds::MAX_BINDINGS
            {
                scan.errors.push((
                    source.file,
                    mandara_i18n::t("The compositor has too many shortcuts to edit at once.")
                        .into(),
                ));
                break;
            }
            scan.sources.push(source);
        }
    }
    super::permissions::mark(&mut scan, Some(&root));
    Session {
        environment: Default::default(),
        target: Target::Cosmic,
        root,
        scan,
        primary_mod_is_alt: false,
    }
}

pub(super) struct Checker;
impl transaction::Backend for Checker {
    fn validate(&self, path: &Path, body: &str) -> Result<()> {
        keybinds::parse(Target::Cosmic, path, body)?;
        Ok(())
    }
    fn check(&self) -> theme::LiveCheck {
        Ok::<(), anyhow::Error>(()).into()
    }
    fn apply(&self) -> Result<()> {
        Ok(())
    }
    fn restore(&self) -> Result<()> {
        Ok(())
    }
    fn version(&self) -> Option<(u32, u32)> {
        None
    }
}

fn defaults_path(custom: &Path) -> Option<PathBuf> {
    let local = custom.with_file_name("defaults");
    if local.exists() {
        return Some(local);
    }
    let home = dirs::data_dir().into_iter();
    let directories =
        std::env::var_os("XDG_DATA_DIRS").unwrap_or_else(|| "/usr/local/share:/usr/share".into());
    catalog_directory(home.chain(std::env::split_paths(&directories)))
        .map(|path| path.join("defaults"))
        .filter(|path| path.is_file())
}

fn catalog_directory(directories: impl IntoIterator<Item = PathBuf>) -> Option<PathBuf> {
    directories
        .into_iter()
        .map(|path| path.join("cosmic/com.system76.CosmicSettings.Shortcuts/v1"))
        .find(|path| path.is_dir())
}

pub(super) fn save(
    session: &Session,
    edit: &keybinds::PreparedEdit,
    live: transaction::Live<'_>,
    backend: &dyn transaction::Backend,
) -> Result<Saved> {
    let path = &session.root;
    let new = keybinds::cosmic::identity(edit.binding())?;
    for source in &session.scan.sources {
        for (index, row) in source.bindings.iter().enumerate() {
            ensure!(
                source.file == edit.id.file && index == edit.id.index
                    || row.read_only.is_some()
                    || keybinds::cosmic::identity(row)? != new,
                "{}",
                mandara_i18n::t(
                    "Another compositor shortcut already uses this key. Edit that shortcut or choose a different key."
                )
            );
        }
    }
    let original = if path.exists() {
        crate::app_themes::apply::read_text(path)?
    } else {
        String::new()
    };
    let next = keybinds::cosmic::override_default(
        if original.is_empty() { "{}" } else { &original },
        &edit.old_binding,
        edit.binding(),
    )?;
    // Nothing, not even the folder, is made for a request already stopped.
    live.ticket.live()?;
    if let Some(parent) = path.parent() {
        std::fs::create_dir_all(parent)?;
    }
    publish(
        session,
        path,
        None,
        &original,
        &next,
        live,
        backend,
    )
}

pub(super) fn undo(
    session: &Session,
    undo: &TextUndo,
    live: transaction::Live<'_>,
    backend: &dyn transaction::Backend,
) -> Result<Saved> {
    ensure!(
        undo.file == session.root,
        "COSMIC undo belongs to another configuration"
    );
    let original = crate::app_themes::apply::read_text(&undo.file)?;
    let next = undo.apply(&original)?;
    publish(
        session,
        &undo.file,
        Some(&undo.target),
        &original,
        &next,
        live,
        backend,
    )
}

fn publish(
    session: &Session,
    path: &Path,
    expected: Option<&Path>,
    original: &str,
    next: &str,
    live: transaction::Live<'_>,
    backend: &dyn transaction::Backend,
) -> Result<Saved> {
    let lock = WriteLock::new(path)?;
    ensure!(
        expected.is_none_or(|expected| expected == lock.target()),
        "COSMIC shortcut path changed"
    );
    // An absent custom map and an empty map have identical native meaning.
    // Undo leaves an empty valid map when it removes the first user override.
    let next = if next.is_empty() { "{}" } else { next };
    let guard = transaction::DocumentGuard {
        session,
        destination: lock.target(),
        live,
        backend,
    };
    guard.begin()?;
    theme::guarded_batch(
        &[FileEdit {
            lock: &lock,
            before: original,
            after: next,
            intermediate: None,
        }],
        &guard,
    )?;
    Ok(Saved {
        undo: Some(Undo::Cosmic(TextUndo::between(
            path.into(),
            lock.target().into(),
            original,
            next,
        ))),
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use super::super::Preferences;
    #[test]
    fn installed_catalog_priority_is_chosen_by_directory_before_entry_lookup() {
        let directory = tempfile::tempdir().unwrap();
        let first = directory.path().join("first");
        let second = directory.path().join("second");
        let suffix = "cosmic/com.system76.CosmicSettings.Shortcuts/v1";
        std::fs::create_dir_all(first.join(suffix)).unwrap();
        std::fs::create_dir_all(second.join(suffix)).unwrap();
        std::fs::write(second.join(suffix).join("defaults"), "{}").unwrap();
        let selected = catalog_directory([first.clone(), second]).unwrap();
        assert_eq!(selected, first.join(suffix));
        assert!(!selected.join("defaults").exists());
    }
    #[test]
    fn user_defaults_load_without_a_custom_file_and_shadowed_defaults_stay_visible() {
        let directory = tempfile::tempdir().unwrap();
        let custom = directory.path().join("custom");
        std::fs::write(
            custom.with_file_name("defaults"),
            "{(modifiers:[Super],key:\"q\"):Close}",
        )
        .unwrap();
        let session = load(custom.clone());
        assert!(session.scan.errors.is_empty());
        assert_eq!(session.scan.sources.len(), 1);
        assert!(session.scan.sources[0].bindings[0].read_only.is_none());
        std::fs::write(&custom, "{(modifiers:[Super],key:\"q\"):Disable}").unwrap();
        let session = load(custom);
        assert_eq!(session.scan.sources.len(), 2);
        assert!(session.scan.sources[1].bindings[0].read_only.is_some());
    }

    #[test]
    fn default_edits_and_compact_undo_touch_only_user_overrides() {
        let directory = tempfile::tempdir().unwrap();
        let custom = directory.path().join("custom");
        let defaults = custom.with_file_name("defaults");
        let catalog = "{(modifiers:[Super],key:\"q\"):Close,(modifiers:[Alt],key:\"F4\"):Close}";
        let personal =
            "// personal\n{ (modifiers:[Alt],key:\"F12\"): Spawn(\"foot\") } // trailing }\n";
        std::fs::write(&defaults, catalog).unwrap();
        std::fs::write(&custom, personal).unwrap();
        let session = load(custom.clone());
        let source = session
            .scan
            .sources
            .iter()
            .find(|source| source.file == defaults)
            .unwrap();
        let id = source.binding_id(0).unwrap();
        let edit = keybinds::prepare(
            Target::Cosmic,
            &id,
            &["[Super]".into(), "\"w\"".into(), "Close".into()],
        )
        .unwrap();
        let initial = Preferences {
            target: Target::Cosmic,
            manage: false,
            keybinds: Vec::new(),
            editing: None,
        };
        let preferences = || Ok(initial.clone());
        let ticket = super::super::Stops::default().ticket(0);
        let live = transaction::Live { initial: &initial, preferences: &preferences, ticket: &ticket };
        let saved = save(&session, &edit, live, &Checker).unwrap();
        let Undo::Cosmic(inverse) = saved.undo.unwrap() else {
            panic!("default edit has a document undo")
        };
        assert!(serde_json::to_vec(&inverse).unwrap().len() < 1024);
        assert_eq!(std::fs::read_to_string(&defaults).unwrap(), catalog);
        assert_eq!(
            keybinds::scan_from(Target::Cosmic, &custom).sources[0]
                .bindings
                .len(),
            3
        );
        let session = load(custom.clone());
        undo(&session, &inverse, live, &Checker).unwrap();
        assert_eq!(std::fs::read_to_string(&custom).unwrap(), personal);
        std::fs::write(&custom, format!("{personal}// later edit\n")).unwrap();
        assert!(
            undo(
                &load(custom.clone()),
                &inverse,
                live,
                &Checker
            )
            .is_err()
        );
        assert!(
            std::fs::read_to_string(custom)
                .unwrap()
                .ends_with("// later edit\n")
        );
    }

    /// The COSMIC checker, with a switch-off landing during one of its runs:
    /// the first is the baseline the transaction waits for before writing,
    /// the second follows the publish, inside the write.
    struct SwitchedOff<'a> {
        runs: std::cell::Cell<u32>,
        at_run: u32,
        off: &'a dyn Fn(),
    }
    impl transaction::Backend for SwitchedOff<'_> {
        fn validate(&self, path: &Path, body: &str) -> Result<()> {
            Checker.validate(path, body)
        }
        fn check(&self) -> theme::LiveCheck {
            self.runs.set(self.runs.get() + 1);
            if self.runs.get() == self.at_run {
                (self.off)();
            }
            Checker.check()
        }
        fn apply(&self) -> Result<()> {
            Ok(())
        }
        fn restore(&self) -> Result<()> {
            Ok(())
        }
        fn version(&self) -> Option<(u32, u32)> {
            None
        }
    }

    fn fixture(directory: &Path) -> (PathBuf, keybinds::PreparedEdit, Session) {
        let custom = directory.join("custom");
        std::fs::write(
            custom.with_file_name("defaults"),
            "{(modifiers:[Super],key:\"q\"):Close}",
        )
        .unwrap();
        std::fs::write(&custom, "// personal\n{}\n").unwrap();
        let session = load(custom.clone());
        let source = session.scan.sources.iter().find(|source| source.file != custom).unwrap();
        let edit = keybinds::prepare(
            Target::Cosmic,
            &source.binding_id(0).unwrap(),
            &["[Super]".into(), "\"w\"".into(), "Close".into()],
        )
        .unwrap();
        (custom, edit, session)
    }

    fn files(directory: &Path) -> Vec<(std::ffi::OsString, String)> {
        let mut files: Vec<_> = std::fs::read_dir(directory)
            .unwrap()
            .map(|entry| {
                let entry = entry.unwrap();
                (entry.file_name(), std::fs::read_to_string(entry.path()).unwrap())
            })
            .collect();
        files.sort();
        files
    }

    fn preferences(editing: Option<super::super::Editing>) -> Preferences {
        Preferences { target: Target::Cosmic, manage: false, keybinds: Vec::new(), editing }
    }

    /// CodeRabbit #356: a Save waiting while Keyboard shortcuts goes off
    /// (in Studio, or in the shell only, or off and straight back on)
    /// writes nothing once the wait ends: no file, backup or journal.
    #[test]
    fn a_switch_off_while_a_save_waits_writes_nothing() {
        use super::super::{Editing, SWITCHED_OFF, Stops};
        for case in ["studio", "shell", "shell off and on"] {
            let directory = tempfile::tempdir().unwrap();
            let (_, edit, session) = fixture(directory.path());
            let before = files(directory.path());
            let stops = Stops::default();
            let ticket = stops.ticket(0);
            let shell = std::cell::Cell::new(Editing { on: true, switch_offs: 0 });
            let off = || match case {
                "studio" => stops.stop(),
                "shell" => shell.set(Editing { on: false, switch_offs: 1 }),
                _ => shell.set(Editing { on: true, switch_offs: 1 }),
            };
            let initial = preferences(Some(shell.get()));
            let read = || Ok(preferences(Some(shell.get())));
            let backend = SwitchedOff { runs: Default::default(), at_run: 1, off: &off };
            let live = transaction::Live { initial: &initial, preferences: &read, ticket: &ticket };
            let Err(error) = save(&session, &edit, live, &backend) else { panic!("{case}: a stopped save writes nothing") };
            assert_eq!(format!("{error:#}"), mandara_i18n::t(SWITCHED_OFF).to_string(), "{case}");
            assert_eq!(backend.runs.get(), 1, "{case}: stopped right after the wait");
            assert_eq!(files(directory.path()), before, "{case}: nothing written");
        }
    }

    /// A Save past its last check when the plugin goes off finishes as one
    /// unit, and its undo still works once the plugin is back on.
    #[test]
    fn a_switch_off_during_the_write_finishes_it_and_keeps_its_undo() {
        use super::super::{Editing, Stops};
        let directory = tempfile::tempdir().unwrap();
        let (custom, edit, session) = fixture(directory.path());
        let personal = std::fs::read_to_string(&custom).unwrap();
        let stops = Stops::default();
        let ticket = stops.ticket(0);
        let shell = std::cell::Cell::new(Editing { on: true, switch_offs: 0 });
        let off = || {
            stops.stop();
            shell.set(Editing { on: false, switch_offs: 1 });
        };
        let initial = preferences(Some(shell.get()));
        let read = || Ok(preferences(Some(shell.get())));
        let backend = SwitchedOff { runs: Default::default(), at_run: 2, off: &off };
        let live = transaction::Live { initial: &initial, preferences: &read, ticket: &ticket };
        let saved = save(&session, &edit, live, &backend).unwrap();
        assert_eq!(backend.runs.get(), 2);
        assert!(ticket.stopped(), "the switch-off landed inside the write");
        let edited = std::fs::read_to_string(&custom).unwrap();
        assert_ne!(edited, personal, "published completely");
        assert_eq!(keybinds::scan_from(Target::Cosmic, &custom).sources[0].bindings.len(), 2);
        assert!(
            files(directory.path()).iter().all(|(name, _)| !name.to_string_lossy().ends_with(".mandara-txn")),
            "the transaction committed"
        );
        let Some(Undo::Cosmic(inverse)) = saved.undo else {
            panic!("a committed save keeps its undo")
        };
        // Still off: the undo waits.
        let undo_ticket = stops.ticket(0);
        let live = transaction::Live { initial: &initial, preferences: &read, ticket: &undo_ticket };
        assert!(undo(&load(custom.clone()), &inverse, live, &Checker).is_err());
        assert_eq!(std::fs::read_to_string(&custom).unwrap(), edited);
        // Back on: Studio's next ticket counts the switch-off.
        shell.set(Editing { on: true, switch_offs: 1 });
        let back_on = preferences(Some(shell.get()));
        let undo_ticket = stops.ticket(1);
        let live = transaction::Live { initial: &back_on, preferences: &read, ticket: &undo_ticket };
        undo(&load(custom.clone()), &inverse, live, &Checker).unwrap();
        assert_eq!(std::fs::read_to_string(&custom).unwrap(), personal);
    }
}
