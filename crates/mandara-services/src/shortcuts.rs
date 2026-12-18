//! Short-lived native shortcut scans and reversible, field-scoped saves.

mod cosmic;
mod kwin;
mod native;
mod permissions;
mod ticket;
mod transaction;

pub use ticket::{Editing, PLUGIN_ID, SWITCHED_OFF, Stops, Ticket};

use std::path::{Path, PathBuf};

use anyhow::{Context as _, Result, ensure};
use mandara_config::{
    compositor::{Keybind, Target},
    keybinds::{self, BindingId, Scan, TextUndo, UndoEdit},
};
use mandara_i18n::t;

/// Only binding preferences cross the process boundary; no shell config is retained.
#[derive(Clone, Debug, PartialEq, serde::Serialize, serde::Deserialize)]
pub struct Preferences {
    pub target: Target,
    pub manage: bool,
    pub keybinds: Vec<Keybind>,
    /// The Keyboard shortcuts plugin, which a [`Ticket`] checks. A shell
    /// older than the plugin sends none.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub editing: Option<Editing>,
}

impl Preferences {
    /// Whether the bindings a save writes are unchanged. The plugin's state
    /// is left out on purpose: a [`Ticket`] checks it before the write
    /// begins, and a write already under way finishes as one unit.
    fn same_bindings(&self, other: &Self) -> bool {
        let Self { target, manage, keybinds, editing: _ } = self;
        *target == other.target && *manage == other.manage && *keybinds == other.keybinds
    }
}

#[derive(Debug, serde::Serialize)]
pub struct Session {
    pub target: Target,
    pub root: PathBuf,
    pub scan: Scan,
    pub primary_mod_is_alt: bool,
    #[serde(skip)]
    pub environment: mandara_config::compositor::IncludeEnvironment,
}

impl Session {
    fn selected(&self, id: &BindingId) -> Result<&keybinds::Binding> {
        let row = self.scan.sources.iter()
            .find(|source| source.file == id.file && source.target == id.target && source.fingerprint == id.fingerprint)
            .and_then(|source| source.bindings.get(id.index))
            .ok_or_else(|| anyhow::anyhow!("{}", t("The compositor shortcuts changed while they were being checked. Refresh the list and try again.")))?;
        if let Some(reason) = row.read_only {
            anyhow::bail!("{}", t(reason));
        }
        Ok(row)
    }
}

#[derive(serde::Serialize)]
pub struct Saved {
    pub undo: Option<Undo>,
}

#[derive(Clone, Debug, serde::Serialize, serde::Deserialize)]
pub enum Undo {
    Native(UndoEdit),
    Cosmic(TextUndo),
}

pub fn load() -> Result<Session> {
    let target = mandara_compositor::detected()
        .map(mandara_compositor::CompositorKind::target)
        .ok_or_else(|| anyhow::anyhow!("{}", t("No supported compositor is running.")))?;
    let native = mandara_compositor::native_config::running(target)?;
    let root = native
        .file
        .unwrap_or_else(|| keybinds::default_root(target));
    if target == Target::Cosmic {
        return Ok(cosmic::load(root));
    }
    let environment = native.environment.unwrap_or_default();
    let mut scan = keybinds::scan_roots_in(
        target,
        std::iter::once(root.clone()).chain(native.additional_files),
        &environment,
    );
    if target == Target::Niri {
        let nested = mandara_compositor::niri::NiriDriver::from_env()
            .context(t(
                "The compositor connection is unavailable. No files were changed.",
            ))?
            .is_nested()?;
        keybinds::resolve_niri_mod(&mut scan, nested);
    }
    permissions::mark(&mut scan, None);
    lock_ambiguous_river(target, &mut scan);
    Ok(Session {
        target,
        root,
        scan,
        primary_mod_is_alt: native.primary_mod_is_alt,
        environment,
    })
}

/// The first file of the transaction a request on `file` runs, where an
/// interrupted one keeps its journal: COSMIC writes its one custom map (the
/// session's root), every other compositor the edited file first.
fn transaction_file<'a>(session: &'a Session, file: &'a Path) -> &'a Path {
    if session.target == Target::Cosmic { &session.root } else { file }
}

/// Waits for the shared compositor lock (the plugin may go off during the
/// wait), loads the session and puts back an earlier
/// interrupted transaction on `file` (a crash, or a rollback that couldn't
/// restore a file), then checks Studio's word. The repair runs whether or
/// not this request still stands, so the native file and Mandara's drop-in
/// never stay out of step until a wanted edit comes along; it writes nothing
/// of this request's own. Its failure is reported before a switch-off is.
fn load_recovered(ticket: &Ticket, file: &Path) -> Result<(std::fs::File, Session)> {
    let lock = mandara_config::compositor_theme::lock()?;
    Ok((lock, recovered(ticket, load(), file)?))
}

/// [`load_recovered`] past the lock, with the session as `load` left it.
fn recovered(ticket: &Ticket, session: Result<Session>, file: &Path) -> Result<Session> {
    if let Ok(session) = &session {
        recover(transaction_file(session, file))?;
    }
    ticket.live()?;
    session
}

/// Puts back an interrupted transaction whose first file is `file`.
fn recover(file: &Path) -> Result<()> {
    mandara_config::doctor::theme::recover_interrupted(file).map(drop)
}

/// Called on one blocking worker. A caller keeps only one mutation in flight.
/// The preferences callback reads the live shell after acquiring the shared lock.
/// `ticket` stops the save if Keyboard shortcuts goes off before it writes
/// (see [`Ticket`]).
pub fn save(
    id: &BindingId,
    values: &[String],
    ticket: &Ticket,
    preferences: &dyn Fn() -> Result<Preferences>,
) -> Result<Saved> {
    let (_lock, session) = load_recovered(ticket, &id.file)?;
    ensure!(
        session.scan.errors.is_empty(),
        "{}",
        t("Resolve the shortcut configuration errors before saving.")
    );
    session.selected(id)?;
    let edit = keybinds::prepare(session.target, id, values)?;
    if !edit.changed() {
        return Ok(Saved { undo: None });
    }
    check_destination(&session, &edit)?;
    let preferences_before = preferences()?;
    ticket.admit(&preferences_before)?;
    ensure!(
        preferences_before.target == session.target,
        "{}",
        t("The running compositor changed. Refresh the list and try again.")
    );
    let backend = native::Native::new(&session, &edit)?;
    let live = transaction::Live {
        initial: &preferences_before,
        preferences,
        ticket,
    };
    if session.target == Target::KWin {
        return kwin::save(&session, &edit, live, &backend);
    }
    if session.target == Target::Cosmic && edit.id.file != session.root {
        return cosmic::save(&session, &edit, live, &backend);
    }
    transaction::apply(&session, &edit, live, &backend)?;
    Ok(Saved {
        undo: edit.undo().map(Undo::Native),
    })
}

fn check_destination(session: &Session, edit: &keybinds::PreparedEdit) -> Result<()> {
    if session.target != Target::River {
        return Ok(());
    }
    let destination = keybinds::river::identity(edit.binding());
    let original = keybinds::river::identity(&edit.old_binding);
    ensure!(destination.is_some(), "{}", t(keybinds::river::UNRESOLVED));
    for source in &session.scan.sources {
        for (index, row) in source.bindings.iter().enumerate() {
            if source.target == edit.id.target && index == edit.id.index {
                continue;
            }
            ensure!(
                keybinds::river::identity(row).is_some(),
                "{}",
                t(keybinds::river::UNRESOLVED)
            );
            ensure!(
                destination != keybinds::river::identity(row)
                    && original != keybinds::river::identity(row),
                "{}",
                t(
                    "Another compositor shortcut already uses this key. Edit that shortcut or choose a different key."
                )
            );
        }
    }
    Ok(())
}

fn lock_ambiguous_river(target: Target, scan: &mut Scan) {
    if target != Target::River {
        return;
    }
    if target == Target::River
        && scan
            .sources
            .iter()
            .flat_map(|source| &source.bindings)
            .any(|row| keybinds::river::identity(row).is_none())
    {
        for row in scan
            .sources
            .iter_mut()
            .flat_map(|source| &mut source.bindings)
        {
            row.read_only.get_or_insert(keybinds::river::UNRESOLVED);
        }
    }
    let mut seen = std::collections::BTreeSet::new();
    let mut duplicates = std::collections::BTreeSet::new();
    for identity in scan
        .sources
        .iter()
        .flat_map(|source| &source.bindings)
        .filter_map(keybinds::river::identity)
    {
        if !seen.insert(identity.clone()) {
            duplicates.insert(identity);
        }
    }
    for row in scan
        .sources
        .iter_mut()
        .flat_map(|source| &mut source.bindings)
    {
        if keybinds::river::identity(row).is_some_and(|identity| duplicates.contains(&identity)) {
            row.read_only.get_or_insert(keybinds::river::UNRESOLVED);
        }
    }
}

/// Undoes a committed save. Like [`save`], `ticket` stops it if Keyboard
/// shortcuts goes off before it writes; the token itself is kept by the
/// caller, so it can be tried again once the plugin is back on.
pub fn undo(
    edit: &Undo,
    ticket: &Ticket,
    preferences: &dyn Fn() -> Result<Preferences>,
) -> Result<Saved> {
    match edit {
        Undo::Native(edit) => save(&edit.id, &edit.values, ticket, preferences),
        Undo::Cosmic(edit) => {
            let (_lock, session) = load_recovered(ticket, &edit.file)?;
            let initial = preferences()?;
            ticket.admit(&initial)?;
            ensure!(
                session.target == Target::Cosmic && initial.target == Target::Cosmic,
                "{}",
                t("The running compositor changed. Refresh the list and try again.")
            );
            ensure!(
                session.scan.errors.is_empty(),
                "{}",
                t("Resolve the shortcut configuration errors before saving.")
            );
            let live = transaction::Live {
                initial: &initial,
                preferences,
                ticket,
            };
            cosmic::undo(&session, edit, live, &cosmic::Checker)
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// CodeRabbit #356: a Save or Undo stopped by a switch-off still puts
    /// back an earlier interrupted transaction first (the native file and
    /// Mandara's drop-in never stay out of step), then writes nothing of
    /// its own; the refusal is remembered. A recovery that fails is
    /// reported, never hidden behind the switch-off.
    #[test]
    fn a_stopped_request_still_puts_back_an_interrupted_transaction() {
        let dir = tempfile::tempdir().unwrap();
        let native = dir.path().join("config.conf");
        let backup = dir.path().join("config.conf.bak");
        std::fs::write(&native, "bind=SUPER,W,killclient\n").unwrap();
        std::fs::write(&backup, "bind=SUPER,Q,killclient\n").unwrap();
        let hash = |body: &str| format!("{:016x}", mandara_theme::templates::fnv1a(body.as_bytes()));
        let journal = mandara_config::doctor::theme::journal_path(&native);
        let record = |backup: &Path| format!(
            "[[files]]\npath = {:?}\nbackup = {:?}\noriginal = {:?}\npublished = [{:?}]\n",
            native.display().to_string(), backup.display().to_string(), hash("bind=SUPER,Q,killclient\n"), hash("bind=SUPER,W,killclient\n"),
        );
        std::fs::write(&journal, record(&backup)).unwrap();
        let session = || Ok(Session { target: Target::Mango, root: native.clone(), scan: keybinds::scan_from(Target::Mango, &native), primary_mod_is_alt: false, environment: Default::default() });
        let stops = Stops::default();
        let ticket = stops.ticket(0);
        stops.stop();
        let error = recovered(&ticket, session(), &native).map(drop).unwrap_err();
        assert_eq!(error.to_string(), t(SWITCHED_OFF).to_string());
        assert!(ticket.refused());
        assert_eq!(std::fs::read_to_string(&native).unwrap(), "bind=SUPER,Q,killclient\n", "put back");
        assert!(!journal.exists(), "finished");
        // A recovery that can't finish is the error, not the switch-off.
        std::fs::write(&native, "bind=SUPER,W,killclient\n").unwrap();
        std::fs::write(&journal, record(&dir.path().join("missing"))).unwrap();
        let ticket = stops.ticket(0);
        stops.stop();
        let error = recovered(&ticket, session(), &native).map(drop).unwrap_err();
        assert!(format!("{error:#}").contains("missing") && !ticket.refused(), "{error:#}");
        assert!(journal.exists(), "kept for the next attempt");
    }

    #[test]
    fn river_programs_with_unaccounted_mappings_lock_every_editable_row() {
        let directory = tempfile::tempdir().unwrap();
        let file = directory.path().join("init");
        let literal = "riverctl map normal Super Q close\n";
        for program in [
            "if true; then riverctl map normal Super W spawn foot; fi\n",
            "riverctl map normal Super W close; riverctl map normal Super E close\n",
            ". ./keys\n",
            "./keys\n",
            "eval \"$keys\"\n",
            "riverctl spawn ./keys\n",
            "riverctl map normal Super W spawn \"$(riverctl map normal Super E close)\"\n",
        ] {
            std::fs::write(&file, format!("{literal}{program}")).unwrap();
            let scan = keybinds::scan_from(Target::River, &file);
            assert!(scan.errors.is_empty(), "{program}: {:?}", scan.errors);
            assert!(
                scan.sources[0]
                    .bindings
                    .iter()
                    .all(|row| row.read_only == Some(keybinds::river::UNRESOLVED)),
                "{program}"
            );
            let id = scan.sources[0].binding_id(0).unwrap();
            let values: Vec<_> = scan.sources[0].bindings[0]
                .fields
                .iter()
                .map(|field| {
                    if field.label == "Key" {
                        "W".into()
                    } else {
                        field.value.clone()
                    }
                })
                .collect();
            assert!(keybinds::prepare(Target::River, &id, &values).is_err());
        }
        std::fs::write(&file, format!("#!/bin/sh\n# map setup\nterminal=foot\nexport XDG_CURRENT_DESKTOP=river\nriverctl border-width 2\n{literal}")).unwrap();
        let scan = keybinds::scan_from(Target::River, &file);
        assert!(scan.sources[0].bindings[0].read_only.is_none());
    }

    #[test]
    fn shadowed_river_sources_cannot_unmap_the_active_later_binding() {
        let directory = tempfile::tempdir().unwrap();
        let file = directory.path().join("init");
        let original =
            "riverctl map normal Super Q close\nriverctl map normal Super Q spawn foot\n";
        std::fs::write(&file, original).unwrap();
        let mut session = Session {
            target: Target::River,
            root: file.clone(),
            scan: keybinds::scan_from(Target::River, &file),
            primary_mod_is_alt: false,
            environment: Default::default(),
        };
        let source = &session.scan.sources[0];
        for index in 0..source.bindings.len() {
            let row = &source.bindings[index];
            let mut values: Vec<_> = row.fields.iter().map(|field| field.value.clone()).collect();
            values[row
                .fields
                .iter()
                .position(|field| field.label == "Key")
                .unwrap()] = "W".into();
            let edit =
                keybinds::prepare(Target::River, &source.binding_id(index).unwrap(), &values)
                    .unwrap();
            assert!(check_destination(&session, &edit).is_err());
        }
        lock_ambiguous_river(Target::River, &mut session.scan);
        assert!(
            session.scan.sources[0]
                .bindings
                .iter()
                .all(|row| row.read_only == Some(keybinds::river::UNRESOLVED))
        );
        assert_eq!(std::fs::read_to_string(&file).unwrap(), original);
    }

    #[test]
    fn unresolved_river_headers_lock_literal_edits_before_live_mapping_changes() {
        let directory = tempfile::tempdir().unwrap();
        let file = directory.path().join("init");
        let original =
            "riverctl map normal Super Q close\nriverctl map normal \"$mod\" W spawn foot\n";
        std::fs::write(&file, original).unwrap();
        let mut session = Session {
            target: Target::River,
            root: file.clone(),
            scan: keybinds::scan_from(Target::River, &file),
            primary_mod_is_alt: false,
            environment: Default::default(),
        };
        let source = &session.scan.sources[0];
        let mut values: Vec<_> = source.bindings[0]
            .fields
            .iter()
            .map(|field| field.value.clone())
            .collect();
        let key = source.bindings[0]
            .fields
            .iter()
            .position(|field| field.label == "Key")
            .unwrap();
        values[key] = "W".into();
        let edit =
            keybinds::prepare(Target::River, &source.binding_id(0).unwrap(), &values).unwrap();
        assert!(check_destination(&session, &edit).is_err());
        lock_ambiguous_river(Target::River, &mut session.scan);
        assert_eq!(
            session.scan.sources[0].bindings[0].read_only,
            Some(keybinds::river::UNRESOLVED)
        );
        assert_eq!(std::fs::read_to_string(&file).unwrap(), original);
        std::fs::write(
            &file,
            "riverctl map normal Super Q close\nriverctl map normal Super W spawn \"$terminal\"\n",
        )
        .unwrap();
        let mut scan = keybinds::scan_from(Target::River, &file);
        lock_ambiguous_river(Target::River, &mut scan);
        assert!(
            scan.sources[0].bindings[0].read_only.is_none(),
            "computed command arguments do not hide the mapping's identity"
        );
    }

    #[test]
    fn river_rejects_destination_conflicts_before_any_file_or_live_write() {
        let directory = tempfile::tempdir().unwrap();
        let file = directory.path().join("init");
        let original = "riverctl map -layout 2 normal Super Q close\nriverctl map -repeat normal Super W close\n";
        std::fs::write(&file, original).unwrap();
        let session = Session {
            target: Target::River,
            root: file.clone(),
            scan: keybinds::scan_from(Target::River, &file),
            primary_mod_is_alt: false,
            environment: Default::default(),
        };
        let source = &session.scan.sources[0];
        let mut values: Vec<_> = source.bindings[0]
            .fields
            .iter()
            .map(|field| field.value.clone())
            .collect();
        let key = source.bindings[0]
            .fields
            .iter()
            .position(|field| field.label == "Key")
            .unwrap();
        values[key] = "w".into();
        let edit =
            keybinds::prepare(Target::River, &source.binding_id(0).unwrap(), &values).unwrap();
        assert!(
            check_destination(&session, &edit)
                .unwrap_err()
                .to_string()
                .contains("already uses")
        );
        assert_eq!(std::fs::read_to_string(file).unwrap(), original);
    }

    #[test]
    fn stale_identity_precedes_lock_reasons_and_current_locks_explain_the_real_cause() {
        let directory = tempfile::tempdir().unwrap();
        let file = directory.path().join("config.conf");
        std::fs::write(&file, "bind=SUPER,Q,killclient\n").unwrap();
        let mut session = Session {
            environment: Default::default(),
            target: Target::Mango,
            root: file.clone(),
            scan: keybinds::scan_from(Target::Mango, &file),
            primary_mod_is_alt: false,
        };
        let id = session.scan.sources[0].binding_id(0).unwrap();
        session.environment = mandara_config::compositor::IncludeEnvironment::captured([(
            "TOKEN".into(),
            "private-environment-value".into(),
        )]);
        assert!(
            !serde_json::to_string(&session)
                .unwrap()
                .contains("private-environment-value")
        );
        assert!(!format!("{:?}", session.environment).contains("private-environment-value"));
        assert!(session.selected(&id).is_ok());
        let reason = mandara_i18n::tk("Not supported by this compositor");
        session.scan.sources[0].bindings[0].read_only = Some(reason);
        assert_eq!(session.selected(&id).unwrap_err().to_string(), t(reason));
        let mut stale = id;
        stale.fingerprint = stale.fingerprint.wrapping_add(1);
        assert!(
            session
                .selected(&stale)
                .unwrap_err()
                .to_string()
                .contains("changed")
        );
    }
}
