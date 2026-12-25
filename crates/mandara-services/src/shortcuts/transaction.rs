//! Keep native fields, managed bindings and live reload in the same undo boundary.

use anyhow::{Result, ensure};
use mandara_config::{
    compositor::{self, CompositorConfig, ManagedConfig},
    doctor::theme::{self, BatchValidator, FileEdit, LiveCheck},
    keybinds::{self, PreparedEdit},
};
use mandara_i18n::t;
use mandara_theme::templates::WriteLock;
use std::path::Path;

use super::{Preferences, Session, Ticket};

pub(super) trait Backend {
    fn validate(&self, path: &Path, body: &str) -> Result<()>;
    fn check(&self) -> LiveCheck;
    fn apply(&self) -> Result<()>;
    fn restore(&self) -> Result<()>;
    fn version(&self) -> Option<(u32, u32)>;
}

/// The running shell's word on a save: its preferences when the save began,
/// how to read them again, and the request's [`Ticket`].
#[derive(Clone, Copy)]
pub(super) struct Live<'a> {
    pub initial: &'a Preferences,
    pub preferences: &'a dyn Fn() -> Result<Preferences>,
    pub ticket: &'a Ticket,
}

pub(super) struct DocumentGuard<'a> {
    pub session: &'a Session,
    pub destination: &'a Path,
    pub backend: &'a dyn Backend,
    pub live: Live<'a>,
}

impl DocumentGuard<'_> {
    pub fn fresh(&self) -> Result<Preferences> {
        let now = (self.live.preferences)()?;
        ensure!(
            now.same_bindings(self.live.initial),
            "{}",
            t("Mandara's shortcuts changed while saving. Refresh the list and try again.")
        );
        for source in &self.session.scan.sources {
            if source.target != self.destination {
                ensure!(
                    source.unchanged()?,
                    "{}",
                    t(
                        "The compositor shortcuts changed while they were being checked. Refresh the list and try again."
                    )
                );
            }
        }
        Ok(now)
    }

    /// The last check before the first write or backup, after every wait:
    /// still fresh, and Keyboard shortcuts wasn't switched off meanwhile (by
    /// the shell's word, or by the config file when the shell is older than
    /// the plugin). Past it the transaction finishes as one unit (see
    /// [`Ticket`]).
    pub fn begin(&self) -> Result<()> {
        self.live.ticket.live()?;
        let now = self.fresh()?;
        self.live.ticket.admit_last(&now, || mandara_config::plugin_switches::on_disk(&mandara_config::paths::config_file(), super::ticket::PLUGIN_ID))
    }
}

impl BatchValidator for DocumentGuard<'_> {
    fn validate(&self, path: &Path, body: &str) -> Result<()> {
        self.backend.validate(path, body)
    }
    fn before(&self) -> LiveCheck {
        self.backend.check()
    }
    fn begin(&self) -> Result<()> {
        DocumentGuard::begin(self)
    }
    fn after(&self) -> LiveCheck {
        self.backend.check()
    }
    fn apply_live(&self) -> Result<()> {
        self.fresh()?;
        self.backend.apply()
    }
    fn restore_live(&self) -> Result<()> {
        self.backend.restore()
    }
}

pub(super) fn apply(
    session: &Session,
    edit: &PreparedEdit,
    live: Live<'_>,
    backend: &dyn Backend,
) -> Result<()> {
    let initial = live.initial;
    let generated = companion(session)?.unwrap_or_default();
    let companion = (!generated.as_os_str().is_empty()).then_some(generated.as_path());
    let (native, generated_lock) = WriteLock::pair(&edit.id.file, companion)?;
    let dialect = generated_lock
        .as_ref()
        .map_or(generated.as_path(), |lock| lock.target());
    ensure!(
        native.target() == edit.id.target,
        "{}",
        t(
            "The compositor shortcuts changed while they were being checked. Refresh the list and try again."
        )
    );
    let previous = companion.map(keybinds::read_source).transpose()?;
    let mut config = CompositorConfig {
        autostart: false,
        keybinds: initial.keybinds.clone(),
        ..Default::default()
    };
    // With management off, changing a native shortcut must not enable another
    // shell shortcut that was absent from the existing generated file.
    if !initial.manage
        && let Some(previous) = &previous
    {
        let enabled = compositor::parse_chords(session.target, previous);
        config
            .keybinds
            .retain(|bind| enabled.contains(&compositor::target_chord(session.target, bind)));
    }
    let mut managed = ManagedConfig {
        config: &config,
        borders: None,
        existing_chords: Default::default(),
        mandara_bin: mandara_compositor::backend::mandara_binary(),
        version: backend.version(),
        user_autostarts: true,
    };
    managed.existing_chords.extend(
        config
            .keybinds
            .iter()
            .map(|bind| compositor::target_chord(session.target, bind)),
    );
    let bridge = previous
        .as_deref()
        .map(|body| compositor::shortcuts::replace(session.target, dialect, body, &managed))
        .transpose()?;
    let guard = DocumentGuard {
        session,
        destination: &edit.id.target,
        backend,
        live,
    };
    guard.begin()?;
    let native_edit = FileEdit {
        lock: &native,
        before: &edit.original,
        after: edit.body(),
        intermediate: None,
    };
    let mut edits = vec![native_edit];
    if let (Some(lock), Some(before), Some(bridge)) = (&generated_lock, &previous, &bridge) {
        edits.push(FileEdit {
            lock,
            before,
            after: bridge,
            intermediate: Some(bridge),
        });
    }
    let finalize = |index: usize| {
        if index == 0 {
            return Ok(None);
        }
        guard.fresh()?;
        let mut current =
            keybinds::scan_roots_in(session.target, [session.root.clone()], &session.environment);
        if let Some(modifiers) = &session.scan.niri {
            keybinds::resolve_niri_mod(&mut current, modifiers.nested_session);
        }
        ensure!(
            current.errors.is_empty(),
            "{}",
            t("Resolve the shortcut configuration errors before saving.")
        );
        let mut managed = managed.clone();
        managed.existing_chords = if session.target == compositor::Target::Niri {
            current
                .sources
                .iter()
                .flat_map(|source| &source.bindings)
                .filter_map(|row| row.chord.clone())
                .collect()
        } else {
            compositor::existing_chords_checked_in(
                session.target,
                &session.root,
                &session.environment,
            )?
        };
        // TOML and self-managed dialects also expose literal alternatives through
        // the field parser; unresolved expressions remain with the native checker.
        if !matches!(
            session.target,
            compositor::Target::Mango
                | compositor::Target::Sway
                | compositor::Target::Scroll
                | compositor::Target::Hyprland
                | compositor::Target::Niri
        ) {
            managed.existing_chords.extend(
                current
                    .sources
                    .iter()
                    .flat_map(|source| &source.bindings)
                    .filter_map(|row| row.chord.clone()),
            );
        }
        previous
            .as_deref()
            .map(|body| compositor::shortcuts::replace(session.target, dialect, body, &managed))
            .transpose()
    };
    crate::outputs::reload_preserving(&[], true, crate::outputs::current_revision(), || {
        theme::guarded_batch_finalizing(
            &edits,
            &guard,
            companion.map(|_| &finalize as &dyn Fn(usize) -> Result<Option<String>>),
        )
        .map_err(|error| format!("{error:#}"))
    })
    .map_err(anyhow::Error::msg)
}

fn companion(session: &Session) -> Result<Option<std::path::PathBuf>> {
    if !mandara_config::compositor_theme::supported(session.target) {
        return Ok(None);
    }
    let expected = session.target.generated_file();
    let mut found = None;
    for alias in &session.scan.generated {
        let file = std::fs::canonicalize(alias)?;
        let managed = |path: &Path| {
            let name = path.file_name();
            compositor::is_generated(path)
                && (name == expected.file_name()
                    || session.target == compositor::Target::Hyprland
                        && name
                            .is_some_and(|name| name == "hyprland.lua" || name == "hyprland.conf"))
        };
        if managed(alias) || managed(&file) {
            ensure!(
                session
                    .scan
                    .sources
                    .iter()
                    .all(|source| source.target != file),
                "{}",
                t("Resolve the shortcut configuration errors before saving.")
            );
            ensure!(
                found.as_ref().is_none_or(|(_, previous)| *previous == file),
                "{}",
                t(
                    "More than one managed shortcut file is included. Run Config doctor before editing shortcuts."
                )
            );
            // Lock the include's original path, so retargeting any symlink in
            // that path invalidates the transaction as well as its destination.
            if found.is_none() {
                found = Some((alias.clone(), file));
            }
        }
    }
    Ok(found.map(|(alias, _)| alias))
}

#[cfg(test)]
mod tests {
    use super::*;
    use mandara_config::compositor::Target;
    use std::{fs, os::unix::fs::symlink};

    /// The shell's word that never changes, under a ticket nobody stops.
    macro_rules! live {
        ($initial:ident) => {
            Live {
                initial: &$initial,
                preferences: &|| Ok($initial.clone()),
                ticket: &super::super::Stops::default().ticket(0),
            }
        };
    }

    struct UnusedBackend;
    impl Backend for UnusedBackend {
        fn validate(&self, _: &Path, _: &str) -> Result<()> {
            panic!("validation must follow bounded reads")
        }
        fn check(&self) -> LiveCheck {
            panic!("no live check before bounded reads")
        }
        fn apply(&self) -> Result<()> {
            panic!("no live write before bounded reads")
        }
        fn restore(&self) -> Result<()> {
            panic!("no live write before bounded reads")
        }
        fn version(&self) -> Option<(u32, u32)> {
            panic!("version lookup must follow bounded reads")
        }
    }

    struct NoopBackend;
    impl Backend for NoopBackend {
        fn validate(&self, _: &Path, _: &str) -> Result<()> {
            Ok(())
        }
        fn check(&self) -> LiveCheck {
            Ok(()).into()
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

    fn isolated_transaction(test: &str) {
        let directory = tempfile::tempdir().unwrap();
        fs::write(
            directory.path().join(".mandara-shortcut-test"),
            "isolated shortcut transaction\n",
        )
        .unwrap();
        let runtime = directory.path().join("runtime");
        fs::create_dir(&runtime).unwrap();
        let mut command = std::process::Command::new(std::env::current_exe().unwrap());
        command
            .env_clear()
            .env("HOME", directory.path())
            .env("XDG_RUNTIME_DIR", runtime)
            .env("XDG_CONFIG_HOME", directory.path().join("config"))
            .env(
                "DBUS_SESSION_BUS_ADDRESS",
                "unix:path=/nonexistent/mandara-test",
            )
            .env(
                "DBUS_SYSTEM_BUS_ADDRESS",
                "unix:path=/nonexistent/mandara-test",
            )
            .env("MANDARA_ISOLATED_SHORTCUT_TEST", directory.path())
            .args([test, "--ignored", "--exact", "--nocapture"]);
        crate::app_themes::process::native(
            command,
            &std::sync::atomic::AtomicBool::new(false),
            mandara_config::doctor::CHECK_TIMEOUT,
        )
        .unwrap();
    }

    /// CodeRabbit #356: a Save waiting for the shared compositor lock when
    /// Keyboard shortcuts goes off stops as soon as it gets the lock.
    #[test]
    fn a_save_waiting_on_the_compositor_lock_stops_when_switched_off() {
        isolated_transaction("shortcuts::transaction::tests::lock_wait_runs_in_private_environment");
    }

    /// CodeRabbit #356: a MangoWM Save (native file and Mandara's drop-in)
    /// waiting on the checker when the plugin goes off writes nothing.
    #[test]
    fn a_switch_off_while_a_mango_save_waits_writes_nothing() {
        isolated_transaction("shortcuts::transaction::tests::stopped_mango_transaction_runs_in_private_environment");
    }

    /// CodeRabbit #356: a shell older than the plugin reports nothing, yet
    /// can switch it off. A Save still waiting on the checker then reads
    /// the switch from the config file at its last check and writes nothing.
    #[test]
    fn an_older_shells_switch_off_stops_a_waiting_save() {
        isolated_transaction("shortcuts::transaction::tests::older_shell_switch_off_runs_in_private_environment");
    }

    fn private_root() -> std::path::PathBuf {
        let root = std::path::PathBuf::from(std::env::var_os("MANDARA_ISOLATED_SHORTCUT_TEST").expect("run through the isolated parent"));
        assert_eq!(fs::read_to_string(root.join(".mandara-shortcut-test")).unwrap(), "isolated shortcut transaction\n");
        assert!(std::env::var_os("WAYLAND_DISPLAY").is_none());
        assert_eq!(std::env::var_os("HOME").unwrap(), root.as_os_str());
        root
    }

    #[test]
    #[ignore = "launched by the parent test with private paths and no display"]
    fn lock_wait_runs_in_private_environment() {
        let root = private_root();
        assert!(mandara_config::paths::config_dir().starts_with(&root), "the lock is private");
        let stops = super::super::Stops::default();
        let ticket = stops.ticket(0);
        let held = mandara_config::compositor_theme::lock().unwrap();
        let (send, receive) = std::sync::mpsc::channel();
        let waiter = std::thread::spawn(move || {
            let _ = send.send(());
            super::super::load_recovered(&ticket, Path::new("unused")).map(drop).map_err(|error| error.to_string())
        });
        receive.recv().unwrap();
        stops.stop();
        drop(held);
        let error = waiter.join().unwrap().unwrap_err();
        assert_eq!(error, t(super::super::SWITCHED_OFF).to_string());
        let fresh = stops.ticket(0);
        // No compositor runs here, so it goes on to fail loading the session.
        let error = super::super::load_recovered(&fresh, Path::new("unused")).map(drop).unwrap_err();
        assert!(!fresh.refused() && error.to_string() != t(super::super::SWITCHED_OFF), "a request made after the switch-off proceeds");
    }

    #[test]
    #[ignore = "launched by the parent test with private paths and no display"]
    fn stopped_mango_transaction_runs_in_private_environment() {
        stopped_mango_transaction(Some(super::super::Editing { on: true, switch_offs: 0 }), |stops| stops.stop());
    }

    #[test]
    #[ignore = "launched by the parent test with private paths and no display"]
    fn older_shell_switch_off_runs_in_private_environment() {
        // The older shell writes the switch-off; it tells nobody.
        stopped_mango_transaction(None, |_| {
            let mut store = mandara_config::ConfigStore::open_default().unwrap();
            store.update(|c| c.plugins.disabled.push(super::super::PLUGIN_ID.into()));
            store.flush().unwrap();
        });
    }

    /// A MangoWM save whose checker run sees `switch_off` happen.
    fn stopped_mango_transaction(editing: Option<super::super::Editing>, switch_off: fn(&super::super::Stops)) {
        struct StopsOnCheck<'a>(&'a super::super::Stops, fn(&super::super::Stops));
        impl Backend for StopsOnCheck<'_> {
            fn validate(&self, _: &Path, _: &str) -> Result<()> {
                Ok(())
            }
            fn check(&self) -> LiveCheck {
                (self.1)(self.0);
                Ok(()).into()
            }
            fn apply(&self) -> Result<()> {
                panic!("nothing is applied after a switch-off")
            }
            fn restore(&self) -> Result<()> {
                Ok(())
            }
            fn version(&self) -> Option<(u32, u32)> {
                None
            }
        }
        fn listing(directory: &Path) -> Vec<(std::ffi::OsString, Vec<u8>)> {
            let mut files: Vec<_> = fs::read_dir(directory).unwrap().filter_map(|entry| {
                let entry = entry.unwrap();
                entry.file_type().unwrap().is_file().then(|| (entry.file_name(), fs::read(entry.path()).unwrap()))
            }).collect();
            files.sort();
            files
        }
        let root = private_root();
        let generated = root.join("config/mandara/generated/mango.conf");
        fs::create_dir_all(generated.parent().unwrap()).unwrap();
        let file = root.join("config.conf");
        fs::write(&file, format!("source={}\nbind=SUPER,Q,killclient\n", generated.display())).unwrap();
        let config = CompositorConfig {
            autostart: false,
            keybinds: vec![compositor::Keybind::new(&["super"], "space", compositor::BindAction::Mandara("launcher toggle".into()))],
            ..Default::default()
        };
        let managed = ManagedConfig { config: &config, borders: None, existing_chords: Default::default(), mandara_bin: "mandara".into(), version: None, user_autostarts: true };
        fs::write(&generated, compositor::emit(Target::Mango, &managed).text).unwrap();
        let session = Session { target: Target::Mango, root: file.clone(), scan: keybinds::scan_from(Target::Mango, &file), environment: Default::default(), primary_mod_is_alt: false };
        assert!(session.scan.errors.is_empty(), "{:?}", session.scan.errors);
        assert_eq!(session.scan.generated.len(), 1, "the drop-in is part of the transaction");
        let source = &session.scan.sources[0];
        let values = source.bindings[0].fields.iter().map(|field| if field.label == "Key" { "W".into() } else { field.value.clone() }).collect::<Vec<_>>();
        let edit = keybinds::prepare(Target::Mango, &source.binding_id(0).unwrap(), &values).unwrap();
        let (native_before, generated_before) = (listing(&root), listing(generated.parent().unwrap()));
        let initial = Preferences { target: Target::Mango, manage: true, keybinds: config.keybinds.clone(), editing };
        let stops = super::super::Stops::default();
        let ticket = stops.ticket(0);
        let live = Live { initial: &initial, preferences: &|| Ok(initial.clone()), ticket: &ticket };
        let error = apply(&session, &edit, live, &StopsOnCheck(&stops, switch_off)).unwrap_err();
        assert_eq!(format!("{error:#}"), t(super::super::SWITCHED_OFF).to_string());
        assert!(ticket.refused());
        assert_eq!(listing(&root), native_before, "the native file is untouched, with no backup or journal");
        assert_eq!(listing(generated.parent().unwrap()), generated_before, "so is the drop-in");
    }

    #[test]
    fn generated_bindings_preserve_non_overlapping_mango_modes() {
        isolated_transaction(
            "shortcuts::transaction::tests::mango_mode_transaction_runs_in_private_environment",
        );
    }

    #[test]
    fn native_niri_bindings_survive_unrelated_shortcut_edits() {
        isolated_transaction(
            "shortcuts::transaction::tests::niri_conflict_transaction_runs_in_private_environment",
        );
    }

    #[test]
    fn lua_companion_aliases_keep_their_language_when_saving_and_undoing() {
        isolated_transaction("shortcuts::transaction::tests::lua_companion_transaction_runs_in_private_environment");
    }

    #[test]
    #[ignore = "launched by the parent test with private paths and no display"]
    fn lua_companion_transaction_runs_in_private_environment() {
        let root = std::path::PathBuf::from(std::env::var_os("MANDARA_ISOLATED_SHORTCUT_TEST").expect("run through the isolated parent"));
        assert_eq!(fs::read_to_string(root.join(".mandara-shortcut-test")).unwrap(), "isolated shortcut transaction\n");
        assert!(std::env::var_os("WAYLAND_DISPLAY").is_none());
        let generated = root.join("config/mandara/generated/hyprland.lua");
        let actual = root.join("managed-content");
        fs::create_dir_all(generated.parent().unwrap()).unwrap();
        symlink(&actual, &generated).unwrap();
        let file = root.join("hyprland.lua");
        let original = format!("hl.bind(\"SUPER + Q\", hl.dsp.window.close())\npcall(dofile, {:?})\n", generated.to_str().unwrap());
        fs::write(&file, &original).unwrap();
        let config = CompositorConfig { autostart: false, keybinds: vec![compositor::Keybind::new(&["super"], "space", compositor::BindAction::Mandara("launcher toggle".into()))], ..Default::default() };
        let managed = ManagedConfig { config: &config, borders: None, existing_chords: Default::default(), mandara_bin: mandara_compositor::backend::mandara_binary(), version: None, user_autostarts: true };
        let before = format!("{}-- personal tail\n", compositor::emit_hyprland_lua(&managed).text);
        fs::write(&actual, &before).unwrap();
        let initial = Preferences { target: Target::Hyprland, manage: true, keybinds: config.keybinds.clone(), editing: None };
        let scan = || Session { target: Target::Hyprland, root: file.clone(), scan: keybinds::scan_from(Target::Hyprland, &file), environment: Default::default(), primary_mod_is_alt: false };
        let session = scan();
        assert!(session.scan.errors.is_empty(), "{:?}", session.scan.errors);
        let source = &session.scan.sources[0];
        let values = source.bindings[0].fields.iter().map(|field| if field.label == "Shortcut" { "\"SUPER + W\"".into() } else { field.value.clone() }).collect::<Vec<_>>();
        let edit = keybinds::prepare(Target::Hyprland, &source.binding_id(0).unwrap(), &values).unwrap();
        apply(&session, &edit, live!(initial), &NoopBackend).unwrap();
        assert_eq!(fs::read_to_string(&file).unwrap(), original.replace("SUPER + Q", "SUPER + W"));
        assert_eq!(fs::read_link(&generated).unwrap(), actual);
        let after = fs::read_to_string(&actual).unwrap();
        assert!(after.contains("pcall(hl.bind,"));
        assert!(!after.contains("bind = "));
        assert!(after.ends_with("-- personal tail\n"));
        let undo = edit.undo().unwrap();
        let edit = keybinds::prepare(Target::Hyprland, &undo.id, &undo.values).unwrap();
        apply(&scan(), &edit, live!(initial), &NoopBackend).unwrap();
        assert_eq!(fs::read_to_string(file).unwrap(), original);
        assert_eq!(fs::read_to_string(actual).unwrap(), before);
    }

    #[test]
    #[ignore = "launched by the parent test with private paths and no display"]
    fn mango_mode_transaction_runs_in_private_environment() {
        let root = std::path::PathBuf::from(
            std::env::var_os("MANDARA_ISOLATED_SHORTCUT_TEST")
                .expect("run through the isolated parent"),
        );
        assert_eq!(
            fs::read_to_string(root.join(".mandara-shortcut-test")).unwrap(),
            "isolated shortcut transaction\n"
        );
        assert!(std::env::var_os("WAYLAND_DISPLAY").is_none());
        assert_eq!(std::env::var_os("HOME").unwrap(), root.as_os_str());
        let generated = root.join("config/mandara/generated/mango.conf");
        fs::create_dir_all(generated.parent().unwrap()).unwrap();
        let file = root.join("config.conf");
        let original = format!(
            "key_mode=resize\nbind=SUPER,space,spawn,foot\nkey_mode=default\nsource={}\nbind=SUPER,Q,killclient\n",
            generated.display()
        );
        fs::write(&file, &original).unwrap();
        let bind = compositor::Keybind::new(
            &["super"],
            "space",
            compositor::BindAction::Mandara("launcher toggle".into()),
        );
        let config = CompositorConfig {
            autostart: false,
            keybinds: vec![bind.clone()],
            ..Default::default()
        };
        let managed = ManagedConfig {
            config: &config,
            borders: None,
            existing_chords: Default::default(),
            mandara_bin: "mandara".into(),
            version: None,
            user_autostarts: true,
        };
        fs::write(&generated, compositor::emit(Target::Mango, &managed).text).unwrap();
        let initial = Preferences {
            target: Target::Mango,
            manage: true,
            keybinds: config.keybinds.clone(),
            editing: None,
        };
        let session = Session {
            target: Target::Mango,
            root: file.clone(),
            scan: keybinds::scan_from(Target::Mango, &file),
            environment: Default::default(),
            primary_mod_is_alt: false,
        };
        assert!(session.scan.errors.is_empty(), "{:?}", session.scan.errors);
        let source = &session.scan.sources[0];
        let row = &source.bindings[1];
        let values = row
            .fields
            .iter()
            .map(|field| {
                if field.label == "Key" {
                    "W".into()
                } else {
                    field.value.clone()
                }
            })
            .collect::<Vec<_>>();
        let edit =
            keybinds::prepare(Target::Mango, &source.binding_id(1).unwrap(), &values).unwrap();
        apply(
            &session,
            &edit,
            live!(initial),
            &NoopBackend,
        )
        .unwrap();
        assert_eq!(
            fs::read_to_string(&file).unwrap(),
            original.replace("SUPER,Q", "SUPER,W")
        );
        assert!(
            compositor::parse_chords(Target::Mango, &fs::read_to_string(&generated).unwrap())
                .contains(&compositor::target_chord(Target::Mango, &bind))
        );
    }

    #[test]
    #[ignore = "launched by the parent test with private paths and no display"]
    fn niri_conflict_transaction_runs_in_private_environment() {
        let root = std::path::PathBuf::from(
            std::env::var_os("MANDARA_ISOLATED_SHORTCUT_TEST")
                .expect("run through the isolated parent"),
        );
        assert_eq!(
            fs::read_to_string(root.join(".mandara-shortcut-test")).unwrap(),
            "isolated shortcut transaction\n"
        );
        assert!(std::env::var_os("WAYLAND_DISPLAY").is_none());
        assert_eq!(std::env::var_os("HOME").unwrap(), root.as_os_str());
        for (nested, modifier) in [(false, "alt"), (true, "mod5")] {
            let directory = root.join(if nested { "nested" } else { "normal" });
            fs::create_dir(&directory).unwrap();
            let generated = root.join("config/mandara/generated/niri.kdl");
            fs::create_dir_all(generated.parent().unwrap()).unwrap();
            fs::write(&generated, "").unwrap();
            fs::write(
                directory.join("input.kdl"),
                "input {\n mod-key \"Alt\"\n mod-key-nested \"Mod5\"\n}\n",
            )
            .unwrap();
            let file = directory.join("config.kdl");
            let original = format!(
                "include \"input.kdl\"\nbinds {{\n Mod+Space {{ close-window; }}\n Mod+Q {{ close-window; }}\n}}\ninclude {:?}\n",
                generated.to_string_lossy()
            );
            fs::write(&file, &original).unwrap();
            let mut scan = keybinds::scan_from(Target::Niri, &file);
            keybinds::resolve_niri_mod(&mut scan, nested);
            assert!(scan.errors.is_empty(), "{:?}", scan.errors);
            let bind = compositor::Keybind::new(
                &[modifier],
                "space",
                compositor::BindAction::Mandara("launcher toggle".into()),
            );
            let config = CompositorConfig {
                autostart: false,
                keybinds: vec![bind],
                ..Default::default()
            };
            let managed = ManagedConfig {
                config: &config,
                borders: None,
                existing_chords: scan
                    .sources
                    .iter()
                    .flat_map(|source| &source.bindings)
                    .filter_map(|row| row.chord.clone())
                    .collect(),
                mandara_bin: "mandara".into(),
                version: None,
                user_autostarts: true,
            };
            fs::write(&generated, compositor::emit(Target::Niri, &managed).text).unwrap();
            let initial = Preferences {
                target: Target::Niri,
                manage: true,
                keybinds: config.keybinds.clone(),
                editing: None,
            };
            let session = Session {
                target: Target::Niri,
                root: file.clone(),
                scan,
                environment: Default::default(),
                primary_mod_is_alt: modifier == "alt",
            };
            let source = session
                .scan
                .sources
                .iter()
                .find(|source| source.file == file)
                .unwrap();
            let row = source
                .bindings
                .iter()
                .position(|row| {
                    row.fields
                        .iter()
                        .any(|field| field.label == "Shortcut" && field.value == "Mod+Q")
                })
                .unwrap();
            let values = source.bindings[row]
                .fields
                .iter()
                .map(|field| {
                    if field.label == "Shortcut" {
                        "Mod+W".into()
                    } else {
                        field.value.clone()
                    }
                })
                .collect::<Vec<_>>();
            let edit =
                keybinds::prepare(Target::Niri, &source.binding_id(row).unwrap(), &values).unwrap();
            apply(
                &session,
                &edit,
                live!(initial),
                &NoopBackend,
            )
            .unwrap();
            assert_eq!(
                fs::read_to_string(file).unwrap(),
                original.replace("Mod+Q", "Mod+W")
            );
            assert!(
                !compositor::parse_chords(Target::Niri, &fs::read_to_string(generated).unwrap())
                    .contains(&compositor::target_chord(Target::Niri, &config.keybinds[0])),
                "the companion must not replace the native Mod+Space binding"
            );
        }
    }

    #[test]
    fn logical_companion_aliases_keep_their_role_without_claiming_native_sources() {
        let directory = tempfile::tempdir().unwrap();
        let generated = directory.path().join("mandara/generated");
        fs::create_dir_all(&generated).unwrap();
        let file = directory.path().join("outside.conf");
        fs::write(&file, "").unwrap();
        let alias = generated.join("hyprland.conf");
        symlink(&file, &alias).unwrap();
        let mut session = Session {
            target: Target::Hyprland,
            root: directory.path().join("config.conf"),
            scan: Default::default(),
            environment: Default::default(),
            primary_mod_is_alt: false,
        };
        session.scan.generated.push(alias.clone());
        assert_eq!(companion(&session).unwrap(), Some(alias));
        session.scan.sources.push(keybinds::Source {
            file: file.clone(),
            target: file,
            fingerprint: 0,
            bindings: Vec::new(),
        });
        assert!(companion(&session).is_err());
        let native = directory.path().join("hyprland.conf");
        fs::write(&native, "").unwrap();
        let colors = generated.join("app-theme-hyprland.conf");
        symlink(&native, &colors).unwrap();
        session.scan.generated = vec![colors];
        assert!(companion(&session).unwrap().is_none());
    }

    #[test]
    fn oversized_and_fifo_companions_fail_before_native_or_live_mutation() {
        let root = tempfile::tempdir().unwrap();
        let file = root.path().join("config.conf");
        let original = "bind=SUPER,Q,killclient\n";
        fs::write(&file, original).unwrap();
        let directory = root.path().join("mandara/generated");
        fs::create_dir_all(&directory).unwrap();
        let companion = directory.join("mango.conf");
        let mut session = Session {
            target: Target::Mango,
            root: file.clone(),
            scan: keybinds::scan_from(Target::Mango, &file),
            environment: Default::default(),
            primary_mod_is_alt: false,
        };
        session.scan.generated.push(companion.clone());
        let source = &session.scan.sources[0];
        let mut values: Vec<_> = source.bindings[0]
            .fields
            .iter()
            .map(|field| field.value.clone())
            .collect();
        values[1] = "W".into();
        let edit =
            keybinds::prepare(Target::Mango, &source.binding_id(0).unwrap(), &values).unwrap();
        let initial = Preferences {
            target: Target::Mango,
            manage: false,
            keybinds: Vec::new(),
            editing: None,
        };
        fs::write(&companion, vec![b'x'; keybinds::MAX_FILE_BYTES + 1]).unwrap();
        assert!(
            apply(
                &session,
                &edit,
                live!(initial),
                &UnusedBackend
            )
            .is_err()
        );
        assert_eq!(fs::read_to_string(&file).unwrap(), original);
        fs::remove_file(&companion).unwrap();
        rustix::fs::mkfifoat(
            rustix::fs::CWD,
            &companion,
            rustix::fs::Mode::RUSR | rustix::fs::Mode::WUSR,
        )
        .unwrap();
        let (send, receive) = std::sync::mpsc::channel();
        let worker = std::thread::spawn(move || {
            send.send(
                apply(
                    &session,
                    &edit,
                    live!(initial),
                    &UnusedBackend,
                )
                .is_err(),
            )
            .unwrap();
        });
        assert!(
            receive
                .recv_timeout(mandara_config::doctor::CHECK_TIMEOUT)
                .unwrap()
        );
        worker.join().unwrap();
        assert_eq!(fs::read_to_string(&file).unwrap(), original);
    }

    #[test]
    fn the_companion_is_the_actual_included_file_including_aliases_and_lua() {
        let root = tempfile::tempdir().unwrap();
        let directory = root.path().join("mandara/generated");
        fs::create_dir_all(&directory).unwrap();
        let file = directory.join("hyprland.lua");
        let colors = directory.join("app-theme-hyprland.lua");
        let alias = root.path().join("settings");
        fs::write(&file, "").unwrap();
        fs::write(&colors, "").unwrap();
        symlink(&file, &alias).unwrap();
        let mut session = Session {
            environment: Default::default(),
            primary_mod_is_alt: false,
            target: Target::Hyprland,
            root: root.path().join("custom.lua"),
            scan: Default::default(),
        };
        session.scan.generated = vec![colors.clone(), alias.clone(), file.clone()];
        assert_eq!(companion(&session).unwrap(), Some(alias.clone()));
        let selected = companion(&session).unwrap().unwrap();
        let lock = WriteLock::new(&selected).unwrap();
        fs::remove_file(&alias).unwrap();
        symlink(&colors, &alias).unwrap();
        assert!(lock.check_target().is_err());
        drop(lock);
        let other = directory.join("hyprland.conf");
        fs::write(&other, "").unwrap();
        session.scan.generated.push(other);
        assert!(companion(&session).is_err());
        session.scan.generated = vec![alias];
        session.target = Target::Cosmic;
        assert!(companion(&session).unwrap().is_none());
    }
}
