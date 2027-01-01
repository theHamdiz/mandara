//! The files `mandara install` puts in place and `mandara uninstall`
//! removes, all under the user's own prefix and XDG folders.

use std::path::{Path, PathBuf};

/// Studio's desktop entry and icon, embedded so the binary installs on its
/// own (from a release tarball, `cargo install` or a bare download).
pub const DESKTOP_ENTRY: &str = include_str!("../../../packaging/org.mandara.studio.desktop");
pub const ICON_SVG: &[u8] = include_bytes!("../../../packaging/org.mandara.studio.svg");
pub const DESKTOP_FILE: &str = "org.mandara.studio.desktop";
pub const ICON_FILE: &str = "org.mandara.studio.svg";
/// Where they sit below a data folder (and inside a release tarball's `share/`).
pub const APPLICATIONS_DIR: &str = "applications";
pub const ICON_DIR: &str = "icons/hicolor/scalable/apps";
/// The binary's name, in the prefix's `bin/`.
pub const BINARY: &str = "mandara";
/// Mandara's plugin folders below the data folder.
pub const PLUGIN_DIRS: &[&str] = &["mandara/plugins", "mandara/plugins-dev"];
/// The compositor drop-ins Mandara generates (`~/.config/mandara/generated/`).
pub const GENERATED_DIR: &str = "mandara/generated";
pub const GENERATED_DROPINS: &[&str] = &["mango.conf", "hyprland.conf", "niri.kdl", "hyprland.lua", "umbriel.toml", "sway.conf", "scroll.conf", "river.conf", "kwin.conf"];
/// skwir, Mandara's Files app, below the data folder: Mandara's own copy
/// on a home-folder install (`mandara update skwir`).
pub const SKWIR_DIR: &str = "mandara/apps/skwir";
/// In [`SKWIR_DIR`]: which release Mandara installed there, written last,
/// so its presence means a complete copy.
pub const SKWIR_SOURCE_FILE: &str = ".mandara-source";
/// Playhead, Mandara's Music app, below the data folder: Mandara's own copy
/// on a home-folder install (`mandara update playhead`).
pub const PLAYHEAD_DIR: &str = "mandara/apps/playhead";
/// In [`PLAYHEAD_DIR`]: which release Mandara installed there, written
/// last, so a copy without it isn't one.
pub const PLAYHEAD_SOURCE_FILE: &str = ".mandara-source";
/// con, a terminal you can add, below the data folder: Mandara's own copy
/// on a home-folder install (`mandara update con`).
pub const CON_DIR: &str = "mandara/apps/con";
/// In [`CON_DIR`]: which release Mandara installed there, written last, so
/// a copy without it isn't one.
pub const CON_SOURCE_FILE: &str = ".mandara-source";
/// Plasma's XDG autostart entry, distinct from Studio's launcher.
pub const KWIN_AUTOSTART_FILE: &str = "org.mandara.shell.desktop";
/// Ownership contract shared with the KWin setup writer.
pub const KWIN_AUTOSTART_MARKER: &str = "X-Mandara-KWin=true";
/// Mode of the installed binary.
const MODE_EXECUTABLE: u32 = 0o755;
/// How much of a program is written at once ([`write_program`]).
const PROGRAM_PIECE: usize = 64 * 1024;
/// The `Exec=` value the packaged desktop entry starts with.
const EXEC_PREFIX: &str = "Exec=mandara";

/// Writes a program that is about to run, in small pieces. The kernel keeps
/// a file in memory in blocks as large as the writes that made it, and maps
/// a whole block for each bit of code that runs: written at once, the shell
/// started right after an update held nearly twice the code it ran.
pub fn write_program(out: &mut impl std::io::Write, program: &[u8]) -> std::io::Result<()> {
    program.chunks(PROGRAM_PIECE).try_for_each(|piece| out.write_all(piece))
}

/// Where an installation lives.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Paths {
    /// `<prefix>/bin`.
    pub bin_dir: PathBuf,
    /// `$XDG_DATA_HOME` (`~/.local/share`).
    pub data_dir: PathBuf,
    /// `$XDG_CONFIG_HOME` (`~/.config`).
    pub config_dir: PathBuf,
    /// `$XDG_CACHE_HOME` (`~/.cache`).
    pub cache_dir: PathBuf,
    /// `$XDG_STATE_HOME` (`~/.local/state`).
    pub state_dir: PathBuf,
}

impl Paths {
    /// From `--prefix` (default `~/.local`) and the XDG variables.
    pub fn new(prefix: Option<&Path>, home: &Path, env: impl Fn(&str) -> Option<String>) -> Paths {
        let xdg = |key: &str, fallback: &str| env(key).filter(|v| v.starts_with('/')).map(PathBuf::from).unwrap_or_else(|| home.join(fallback));
        let prefix = prefix.map(Path::to_path_buf).unwrap_or_else(|| home.join(".local"));
        Paths { bin_dir: prefix.join("bin"), data_dir: xdg("XDG_DATA_HOME", ".local/share"), config_dir: xdg("XDG_CONFIG_HOME", ".config"), cache_dir: xdg("XDG_CACHE_HOME", ".cache"), state_dir: xdg("XDG_STATE_HOME", ".local/state") }
    }

    pub fn binary(&self) -> PathBuf {
        self.bin_dir.join(BINARY)
    }

    pub fn desktop_entry(&self) -> PathBuf {
        self.data_dir.join(APPLICATIONS_DIR).join(DESKTOP_FILE)
    }

    pub fn icon(&self) -> PathBuf {
        self.data_dir.join(ICON_DIR).join(ICON_FILE)
    }

    /// Every folder an install creates.
    pub fn dirs(&self) -> Vec<PathBuf> {
        let mut out = vec![self.bin_dir.clone(), self.data_dir.join(APPLICATIONS_DIR), self.data_dir.join(ICON_DIR)];
        out.extend(PLUGIN_DIRS.iter().map(|d| self.data_dir.join(d)));
        out
    }

    pub fn generated(&self) -> PathBuf {
        self.config_dir.join(GENERATED_DIR)
    }

    /// Mandara's own copy of skwir.
    pub fn skwir(&self) -> PathBuf {
        self.data_dir.join(SKWIR_DIR)
    }

    /// Mandara's own copy of Playhead.
    pub fn playhead(&self) -> PathBuf {
        self.data_dir.join(PLAYHEAD_DIR)
    }

    /// Mandara's own copy of con.
    pub fn con(&self) -> PathBuf {
        self.data_dir.join(CON_DIR)
    }
}

/// Quotes a path for `Exec=` (desktop entry spec: double quotes, with `"`,
/// `` ` ``, `$` and `\` escaped) when it needs it.
pub fn quote_exec_arg(arg: &str) -> String {
    const RESERVED: &[char] = &[' ', '\t', '\n', '"', '\'', '\\', '>', '<', '~', '|', '&', ';', '$', '*', '?', '#', '(', ')', '`'];
    if !arg.contains(RESERVED) {
        return arg.to_string();
    }
    let mut out = String::from("\"");
    for c in arg.chars() {
        if matches!(c, '"' | '`' | '$' | '\\') {
            out.push('\\');
        }
        out.push(c);
    }
    out.push('"');
    // A desktop-file string value escapes backslashes once more.
    out.replace('\\', "\\\\")
}

/// The desktop entry with `Exec=mandara…` pointing at the installed binary
/// (the prefix need not be on `$PATH`).
pub fn desktop_entry(template: &str, binary: &Path) -> String {
    let exec = format!("Exec={}", quote_exec_arg(&binary.to_string_lossy()));
    let mut out: String = template.lines().map(|l| if let Some(rest) = l.strip_prefix(EXEC_PREFIX) { format!("{exec}{rest}\n") } else { format!("{l}\n") }).collect();
    if !template.ends_with('\n') {
        out.pop();
    }
    out
}

/// Copies `src` to `dst` atomically (a staging file of its own next to it,
/// then a rename: [`install_binaries`]), so a running shell keeps its old
/// executable. Nothing happens when both are the same file.
/// The new binary takes effect on the shell's next start. Installation preserves
/// compositor startup entries and existing display settings. A running supervisor
/// relaunches the executable path it started with; its child uses the new binary
/// only when installation replaces that same path.
pub fn install_binary(src: &Path, dst: &Path) -> std::io::Result<()> {
    install_binaries(&[(src, dst)]).map_err(|e| e.error)
}

/// Why [`install_binaries`] failed.
#[derive(Debug)]
pub struct InstallError {
    /// The destination that failed.
    pub path: PathBuf,
    pub error: std::io::Error,
    /// Destinations already switched that couldn't be put back, newest
    /// first. Empty when everything is as it was before.
    pub unrestored: Vec<Unrestored>,
}

/// A destination [`install_binaries`] switched and couldn't put back.
#[derive(Debug)]
pub struct Unrestored {
    pub path: PathBuf,
    pub error: std::io::Error,
    /// Where the file it replaced is kept (never removed); `None` when there
    /// was none, so the new file couldn't be removed again.
    pub kept: Option<PathBuf>,
}

/// Puts several executables in place together, each `(src, dst)`: all or
/// none.
///
/// 1. Each is copied beside its destination under a staging name of its
///    own (synced, executable), and each destination that exists is kept
///    (a hard link, or a copy, under a name of its own). A copy or
///    permission error removes every staged and kept copy and changes
///    nothing.
/// 2. When more than one file switches, a journal beside the first
///    destination given (switched or not) names every destination, its
///    staged and kept copy (by file name: every destination is in that
///    folder) and the identities a destination can have, before and after
///    the switch, so an install stopped between two renames (killed, or
///    the machine went down) is undone by the next one
///    ([`undo_interrupted`]). A journal already there (an install stopped
///    halfway and not yet undone) is never written over: nothing changes.
/// 3. Each is renamed into place. An error puts every replaced file back
///    (and removes one that wasn't there before); the journal stays only
///    when something couldn't be.
/// 4. The journal goes, then the kept copies. A journal that can't be
///    removed keeps them, and the install fails: the next install or
///    uninstall undoes the switch with them ([`undo_interrupted`]).
///
/// Installing a file over itself is a no-op. On error, the destination
/// concerned is returned with the error, and with every switched
/// destination that couldn't be put back: its error and the file it
/// replaced, which is then kept rather than removed.
pub fn install_binaries(pairs: &[(&Path, &Path)]) -> Result<(), InstallError> {
    install_checked(pairs, &|_, _| Ok(()))
}

/// [`install_binaries`], with `check` asked about each source once it is
/// open and before anything is copied from it: what is copied is exactly
/// the file it accepted, whatever its path holds by then.
pub fn install_checked(pairs: &[(&Path, &Path)], check: &dyn Fn(&Path, &std::fs::File) -> std::io::Result<()>) -> Result<(), InstallError> {
    install_verified(pairs, check, &mut |_, _, _| Ok(()))
}

/// [`install_checked`], with `verify` asked about every destination's
/// file once all are staged and before any is switched: `(src, dst,
/// file)`, where `file` is the staged copy that would be renamed to `dst`
/// (closed, so it can be run), or `dst` itself when `src` already is that
/// file and it stays. An error there changes nothing: every staged and kept
/// copy goes, and the installed files stay as they were.
pub fn install_verified(pairs: &[(&Path, &Path)], check: &dyn Fn(&Path, &std::fs::File) -> std::io::Result<()>, verify: &mut dyn FnMut(&Path, &Path, &Path) -> std::io::Result<()>) -> Result<(), InstallError> {
    finish(prepare_checked(pairs, check, verify)?, &mut |_| {})
}

/// A switch staged by [`prepare`] and not yet made: each destination with
/// its staged file and the kept copy of the file it replaces, and the
/// journal when there is one. Dropping it removes the staged and kept
/// files; the journal is removed by [`finish`].
pub(crate) struct Switch<'a> {
    pub(crate) entries: Vec<(tempfile::TempPath, &'a Path, Option<tempfile::TempPath>)>,
    journal: Option<PathBuf>,
}

/// Steps 1 and 2 of [`install_binaries`].
#[cfg(test)]
pub(crate) fn prepare<'a>(pairs: &[(&Path, &'a Path)]) -> Result<Switch<'a>, InstallError> {
    prepare_checked(pairs, &|_, _| Ok(()), &mut |_, _, _| Ok(()))
}

/// [`prepare`] with the check and verification of [`install_verified`].
fn prepare_checked<'a>(pairs: &[(&Path, &'a Path)], check: &dyn Fn(&Path, &std::fs::File) -> std::io::Result<()>, verify: &mut dyn FnMut(&Path, &Path, &Path) -> std::io::Result<()>) -> Result<Switch<'a>, InstallError> {
    use std::os::unix::fs::PermissionsExt as _;
    // Never over the record of a switch still to be undone.
    if let Some(&(_, first)) = pairs.first()
        && interrupted(first)
    {
        return Err(InstallError { path: journal_path(first), error: std::io::Error::new(std::io::ErrorKind::AlreadyExists, mandara_i18n::t("an install stopped halfway must be undone first; run the install again")), unrestored: Vec::new() });
    }
    // No switch to undo: copies a finished one couldn't be sure to drop go.
    for &(_, dst) in pairs {
        sweep_kept(dst).map_err(|error| InstallError { path: dst.to_path_buf(), error, unrestored: Vec::new() })?;
    }
    let mut entries = Vec::with_capacity(pairs.len());
    let mut before = Vec::with_capacity(pairs.len());
    // What `verify` is asked about: each staged copy (by its place in
    // `entries`) or a destination that stays as it is.
    let mut to_verify: Vec<(&Path, &'a Path, Option<usize>)> = Vec::with_capacity(pairs.len());
    for &(src, dst) in pairs {
        if same_file(src, dst) {
            to_verify.push((src, dst, None));
            continue;
        }
        let at = |error: std::io::Error| InstallError { path: dst.to_path_buf(), error, unrestored: Vec::new() };
        // Opened without waiting (a FIFO put there after it was looked at
        // would hold the lock forever), and checked and copied from that
        // very descriptor.
        let mut source = open_regular(src).map_err(at)?;
        check(src, &source).map_err(at)?;
        let mut tmp = tempfile::Builder::new().prefix(&hidden_prefix(dst)).suffix(STAGED_SUFFIX).tempfile_in(parent(dst)).map_err(at)?;
        std::io::copy(&mut source, tmp.as_file_mut()).map_err(at)?;
        tmp.as_file().set_permissions(std::fs::Permissions::from_mode(MODE_EXECUTABLE)).map_err(at)?;
        tmp.as_file().sync_all().map_err(at)?;
        // What the destination is before the switch (the entry itself,
        // never what a link leads to), then kept.
        let was = entry_identity(dst).map_err(at)?;
        let kept = if was.is_some() { Some(keep(dst).map_err(at)?) } else { None };
        to_verify.push((src, dst, Some(entries.len())));
        entries.push((tmp.into_temp_path(), dst, kept));
        before.push(was);
    }
    // Everything is staged (and closed): checked before anything switches.
    for (src, dst, staged) in to_verify {
        let file = staged.map_or(dst, |i| &*entries[i].0);
        verify(src, dst, file).map_err(|error| InstallError { path: dst.to_path_buf(), error, unrestored: Vec::new() })?;
    }
    // Beside the first destination given, even when that one is already
    // in place: the one place the next install looks.
    let journal = match pairs.first() {
        Some(&(_, first)) if entries.len() > 1 => Some(write_journal(first, &entries, &before).map_err(|error| InstallError { path: journal_path(first), error, unrestored: Vec::new() })?),
        _ => None,
    };
    Ok(Switch { entries, journal })
}

/// Steps 3 and 4 of [`install_binaries`], calling `switched` after each
/// destination is renamed into place (tests make a later step fail there).
pub(crate) fn finish(switch: Switch<'_>, switched: &mut dyn FnMut(&Path)) -> Result<(), InstallError> {
    finish_synced(switch, switched, &sync_folder)
}

/// [`finish`], syncing folders with `sync` ([`sync_folder`]; tests make it
/// fail).
fn finish_synced(switch: Switch<'_>, switched: &mut dyn FnMut(&Path), sync: &dyn Fn(&Path) -> std::io::Result<()>) -> Result<(), InstallError> {
    let Switch { entries, journal } = switch;
    let dirs: Vec<&Path> = entries.iter().map(|(_, dst, _)| parent(dst)).collect();
    let mut done: Vec<(&Path, Option<tempfile::TempPath>)> = Vec::with_capacity(entries.len());
    for (tmp, dst, kept) in entries {
        match tmp.persist(dst) {
            Ok(()) => {
                switched(dst);
                done.push((dst, kept));
            }
            Err(e) => {
                // Put back what was replaced, newest first; what can't be
                // is reported, and the file it replaced kept.
                let mut unrestored = Vec::new();
                for (dst, kept) in done.into_iter().rev() {
                    let failed = match kept {
                        Some(kept) => kept.persist(dst).err().map(|e| (e.error, e.path.keep().ok())),
                        None => std::fs::remove_file(dst).err().map(|e| (e, None)),
                    };
                    if let Some((error, kept)) = failed {
                        unrestored.push(Unrestored { path: dst.to_path_buf(), error, kept });
                    }
                }
                // Everything is back: nothing is left to undo. What
                // couldn't be put back stays journaled (and its file kept),
                // so the next install finishes it.
                // (One that can't be removed names only files that are
                // back: undoing it changes nothing.)
                if unrestored.is_empty() {
                    let _ = remove_journal(journal.as_deref(), sync);
                }
                return Err(InstallError { path: dst.to_path_buf(), error: e.error, unrestored });
            }
        }
    }
    // On disk before the journal goes: a folder that can't be synced keeps
    // the journal and every copy it names, so the next install or
    // uninstall undoes the switch (whatever of it a power loss kept).
    // One file switched (no journal) says so too, but promises no undo:
    // its kept copy stays until the next install clears it.
    if let Err(error) = dirs.iter().try_for_each(|dir| sync(dir)) {
        let path = journal.clone().or_else(|| done.first().map(|(dst, _)| dst.to_path_buf())).unwrap_or_default();
        for (_, kept) in done {
            if let Some(kept) = kept {
                let _ = kept.keep();
            }
        }
        let error = if journal.is_some() {
            std::io::Error::new(error.kind(), mandara_i18n::tf("the files were switched, but they couldn't be saved to disk for certain ({error}); the next install or uninstall puts the previous files back first, so run the install again", &[("error", &error)]))
        } else {
            std::io::Error::new(error.kind(), mandara_i18n::tf("the file was switched, but it couldn't be saved to disk for certain ({error}); if the machine goes down before it is, the previous file may come back (running `sync` saves it now)", &[("error", &error)]))
        };
        return Err(InstallError { path, error, unrestored: Vec::new() });
    }
    // Done: the journal goes before the copies it names, so a journal
    // always finds what it needs to undo the switch. One that can't be
    // removed (or whose removal can't be synced, so a power loss may bring
    // it back) keeps them all: the next install or uninstall undoes this
    // switch with them before it does anything else, and one that finds no
    // journal removes them ([`sweep_kept`]).
    if let (Some(path), Err(error)) = (journal.as_deref(), remove_journal(journal.as_deref(), sync)) {
        for (_, kept) in done {
            if let Some(kept) = kept {
                let _ = kept.keep();
            }
        }
        let error = match error {
            Retired::Kept(error) => std::io::Error::new(error.kind(), mandara_i18n::tf("the files were switched, but the record of the switch couldn't be removed ({error}); the next install or uninstall puts the previous files back first, so run the install again", &[("error", &error)])),
            Retired::NotSynced(error) => std::io::Error::new(
                error.kind(),
                mandara_i18n::tf("the files were switched, but removing the record of the switch couldn't be saved to disk for certain ({error}); the next install removes the copies kept to undo it (if the machine goes down first, it puts the previous files back instead)", &[("error", &error)]),
            ),
        };
        return Err(InstallError { path: path.to_path_buf(), error, unrestored: Vec::new() });
    }
    // The replaced files are dropped (removed) here.
    drop(done);
    Ok(())
}

/// Suffix of the journal of a switch in progress.
const JOURNAL_SUFFIX: &str = "switch";
/// First line of a journal.
const JOURNAL_HEADER: &str = "mandara-switch 2";
/// A field with no value (no kept copy, no file before the switch).
const NONE_FIELD: &str = "-";

/// `.<name>.switch` beside `first`, the first destination of a switch.
fn journal_path(first: &Path) -> PathBuf {
    parent(first).join(format!("{}{JOURNAL_SUFFIX}", hidden_prefix(first)))
}

/// Writes the journal of `entries` beside `first` atomically (synced, then
/// renamed into place without replacing one already there, the folder
/// synced, which must succeed: the kept copies it names were made in that
/// folder, their contents already synced). Each line, hex-encoded and `-` for none: the destination's,
/// its staged file's and its kept copy's file names; then the identities
/// the destination can have: its staged file's (which it keeps once
/// renamed into place), the file's it replaces (`before`) and its kept
/// copy's (the same file when kept as a hard link).
fn write_journal(first: &Path, entries: &[(tempfile::TempPath, &Path, Option<tempfile::TempPath>)], before: &[Option<String>]) -> std::io::Result<PathBuf> {
    use mandara_version::companions::encode_path;
    use std::io::Write as _;
    let name = |p: &Path| p.file_name().map(|n| encode_path(Path::new(n))).ok_or_else(|| std::io::Error::new(std::io::ErrorKind::InvalidInput, p.display().to_string()));
    let id = |id: Option<String>| id.as_deref().map_or_else(|| NONE_FIELD.to_string(), |id| encode_path(Path::new(id)));
    let mut text = format!("{JOURNAL_HEADER}\n");
    for ((staged, dst, kept), was) in entries.iter().zip(before) {
        let new = entry_identity(staged)?.ok_or_else(|| std::io::Error::new(std::io::ErrorKind::NotFound, staged.display().to_string()))?;
        let kept_name = kept.as_deref().map(name).transpose()?.unwrap_or_else(|| NONE_FIELD.to_string());
        let kept_id = kept.as_deref().map(entry_identity).transpose()?.flatten();
        text.push_str(&format!("{} {} {kept_name} {} {} {}\n", name(dst)?, name(staged)?, id(Some(new)), id(was.clone()), id(kept_id)));
    }
    let path = journal_path(first);
    let mut tmp = tempfile::Builder::new().prefix(&hidden_prefix(first)).suffix(STAGED_SUFFIX).tempfile_in(parent(first))?;
    tmp.write_all(text.as_bytes())?;
    tmp.as_file().sync_all()?;
    tmp.persist_noclobber(&path).map_err(|e| e.error)?;
    // The journal and the kept copies it names must be on disk before any
    // file switches: when the folder can't be synced, nothing switches
    // (and the journal goes again).
    if let Err(e) = sync_folder(parent(first)) {
        let _ = std::fs::remove_file(&path);
        return Err(e);
    }
    Ok(path)
}

/// Syncs the folder `dir` (its entries: names created, renamed or
/// removed). A filesystem that can't sync folders at all (`EINVAL`) has
/// nothing more to do.
fn sync_folder(dir: &Path) -> std::io::Result<()> {
    match std::fs::File::open(dir)?.sync_all() {
        Err(e) if e.raw_os_error() == Some(libc::EINVAL) => Ok(()),
        other => other,
    }
}

/// Removes the journal (one already gone counts as removed), its folder
/// synced: an error when that sync fails too (a power loss may bring the
/// journal back).
fn remove_journal(journal: Option<&Path>, sync: &dyn Fn(&Path) -> std::io::Result<()>) -> Result<(), Retired> {
    if let Some(journal) = journal {
        match std::fs::remove_file(journal) {
            Err(e) if e.kind() != std::io::ErrorKind::NotFound => return Err(Retired::Kept(e)),
            _ => {}
        }
        sync(parent(journal)).map_err(Retired::NotSynced)?;
    }
    Ok(())
}

/// Why [`remove_journal`] failed.
#[derive(Debug)]
enum Retired {
    /// The journal is still there: the next install or uninstall undoes the
    /// switch with it.
    Kept(std::io::Error),
    /// The journal is gone, but that isn't surely on disk: the next install
    /// finds no journal and removes the copies it named ([`sweep_kept`]),
    /// unless a power loss brings it back, when it undoes the switch.
    NotSynced(std::io::Error),
}

/// Removes the copies a switch kept of `dst` ([`keep`]) that no journal
/// names any more: left by a switch whose journal went but whose folder
/// couldn't be synced after. Only exactly their names (`.<name>.` six
/// letters or digits `.replaced`). Call with the shell locked and no
/// switch to undo.
fn sweep_kept(dst: &Path) -> std::io::Result<()> {
    let prefix = hidden_prefix(dst);
    let Ok(entries) = std::fs::read_dir(parent(dst)) else { return Ok(()) };
    for entry in entries.flatten() {
        let name = entry.file_name();
        let orphan = name.to_str().and_then(|n| n.strip_prefix(&prefix)?.strip_suffix(KEPT_SUFFIX)).is_some_and(|r| r.len() == KEPT_RAND && r.bytes().all(|b| b.is_ascii_alphanumeric()));
        if orphan {
            match std::fs::remove_file(entry.path()) {
                Err(e) if e.kind() != std::io::ErrorKind::NotFound => return Err(e),
                _ => {}
            }
        }
    }
    Ok(())
}

/// What the entry at `path` is, never following a link: a file's identity
/// ([`mandara_version::companions::identity_of`]), or the link's (or any
/// other entry's) own, so a link, dangling or not, is told apart from what
/// it leads to and from nothing at all. `None`: there is nothing there. Any
/// other error is returned, never taken for either.
fn entry_identity(path: &Path) -> std::io::Result<Option<String>> {
    use std::os::unix::fs::MetadataExt as _;
    match path.symlink_metadata() {
        Ok(m) if m.is_file() => Ok(mandara_version::companions::identity_of(&m)),
        Ok(m) => {
            let kind = if m.file_type().is_symlink() { "link" } else { "other" };
            Ok(Some(format!("{kind} {} {} {} {} {}", m.dev(), m.ino(), m.size(), m.mtime(), m.mtime_nsec())))
        }
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(None),
        Err(e) => Err(e),
    }
}

/// One line of a journal.
struct Journaled {
    dst: PathBuf,
    staged: PathBuf,
    kept: Option<PathBuf>,
    /// The identity the destination has once switched.
    new: String,
    /// The identities it has when it is (again) the file it was before:
    /// that file's, and its kept copy's (`None`: there was no file).
    before: Option<String>,
    kept_id: Option<String>,
}

/// Where a journaled destination stands.
#[derive(Clone, Copy, PartialEq, Eq)]
enum Stands {
    /// The file the switch put there.
    New,
    /// The file it was before the switch (or none, as before).
    Before,
    /// Something else: another writer changed it since.
    Changed,
}

impl Journaled {
    /// Where the destination stands, judged by the entry itself (a link
    /// is never followed). One whose entry can't be read is an error: it is
    /// neither the file nor nothing.
    fn stands(&self) -> std::io::Result<Stands> {
        let now = entry_identity(&self.dst).map_err(|e| std::io::Error::new(e.kind(), format!("{}: {e}", self.dst.display())))?;
        Ok(match now.as_deref() {
            Some(id) if id == self.new => Stands::New,
            Some(id) if self.before.as_deref() == Some(id) || self.kept_id.as_deref() == Some(id) => Stands::Before,
            None if self.before.is_none() => Stands::Before,
            _ => Stands::Changed,
        })
    }

    /// Whether what it was before can be put back: there was nothing, or
    /// its kept copy is still there and still the very entry kept (one
    /// replaced since is neither put back nor removed).
    fn restorable(&self) -> std::io::Result<Restorable> {
        let Some(kept) = &self.kept else { return Ok(Restorable::Yes) };
        let now = entry_identity(kept).map_err(|e| std::io::Error::new(e.kind(), format!("{}: {e}", kept.display())))?;
        Ok(match now {
            None => Restorable::Missing,
            Some(id) if self.kept_id.as_deref() == Some(id.as_str()) => Restorable::Yes,
            Some(_) => Restorable::Replaced,
        })
    }
}

/// Whether a switched destination's previous entry can be put back.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Restorable {
    Yes,
    /// Its kept copy is gone.
    Missing,
    /// Something else is where its kept copy was.
    Replaced,
}

/// What [`undo_interrupted`] did.
#[derive(Debug, Default, PartialEq, Eq)]
pub struct Undo {
    /// The destinations put back.
    pub restored: Vec<PathBuf>,
    /// Why nothing was put back although switched files stand: each
    /// switched destination whose previous file couldn't be (the switch
    /// then stands as a whole). Empty when the undo was complete, or when
    /// another writer's newer state stands.
    pub not_restored: Vec<NotRestored>,
}

/// A switched destination whose previous file couldn't be put back.
#[derive(Debug, PartialEq, Eq)]
pub struct NotRestored {
    /// The destination, left as the switch made it.
    pub dst: PathBuf,
    /// Where its previous file was kept.
    pub kept: PathBuf,
    /// `true`: something else is there now (left as it is); `false`: it
    /// is gone.
    pub replaced: bool,
}

/// The entries of the journal `text`, their files in `dir` (the folder it
/// was found in, however that folder is spelled); `None` when it isn't one,
/// or names anything but a file in that folder.
fn read_journal(text: &str, dir: &Path) -> Option<Vec<Journaled>> {
    use mandara_version::companions::decode_path;
    let name = |hex: &str| {
        let name = decode_path(hex)?;
        let mut parts = name.components();
        matches!((parts.next(), parts.next()), (Some(std::path::Component::Normal(_)), None)).then(|| dir.join(name))
    };
    let id = |hex: &str| decode_path(hex).and_then(|p| p.into_os_string().into_string().ok());
    fn optional<T>(field: &str, read: impl Fn(&str) -> Option<T>) -> Option<Option<T>> {
        if field == NONE_FIELD { Some(None) } else { read(field).map(Some) }
    }
    let mut lines = text.lines();
    if lines.next()? != JOURNAL_HEADER {
        return None;
    }
    lines
        .map(|line| {
            let fields: Vec<&str> = line.split(' ').collect();
            let &[dst, staged, kept, new, before, kept_id] = fields.as_slice() else { return None };
            Some(Journaled { dst: name(dst)?, staged: name(staged)?, kept: optional(kept, name)?, new: id(new)?, before: optional(before, id)?, kept_id: optional(kept_id, id)? })
        })
        .collect()
}

/// The journal at `path`, read from the very file opened without waiting
/// on it ([`open_regular`]): anything but a regular file there (a FIFO
/// with no writer would never answer) is an error, never read, and the
/// undo stops with the journal left for whoever put it there.
fn read_journal_file(path: &Path) -> std::io::Result<String> {
    use std::io::Read as _;
    let mut text = String::new();
    open_regular(path)?.read_to_string(&mut text)?;
    Ok(text)
}

/// Whether a switch whose first destination is `first` was stopped
/// halfway: its journal is still there.
pub fn interrupted(first: &Path) -> bool {
    journal_path(first).symlink_metadata().is_ok()
}

/// The copies a switch stopped halfway beside `first` kept of the files it
/// replaced (what its undo would put back), as its journal names them.
pub fn kept_copies(first: &Path) -> Vec<PathBuf> {
    let Ok(text) = read_journal_file(&journal_path(first)) else { return Vec::new() };
    read_journal(&text, parent(first)).unwrap_or_default().into_iter().filter_map(|e| e.kept).collect()
}

/// Undoes a switch of several executables ([`install_binaries`]) whose
/// first destination is `first` and which was stopped between its renames,
/// so they are the files they were before it again; returns the
/// destinations put back. Call with the shell's lock held.
///
/// Every destination, switched or not, is checked first: it is undone
/// only while each still holds the file the switch put there or the file
/// it replaced (an earlier undo may have put some back). When another
/// writer changed any of them since (an update, or a companion installed
/// beside the new shell), that newer state stands and only the leftover
/// staged and kept copies go. Files are put back before any copy is
/// removed, and the journal goes last, so an undo stopped at any point
/// finishes when run again. A journal that can't be read, or names
/// anything but a file in its folder, is removed. Where each destination
/// stands is judged by the entry itself (a link, dangling or not, is never
/// followed); one that can't be looked at stops the undo with an error and
/// the journal stays. A switched destination whose kept copy is gone, or
/// was replaced by something else, can't be put back, so the switch then
/// stands as it is and [`Undo::not_restored`] names each. An entry that
/// took the place of any kept copy (its destination switched or not) is
/// left alone: only the very copy the switch kept is ever removed.
pub fn undo_interrupted(first: &Path) -> std::io::Result<Undo> {
    let journal = journal_path(first);
    let text = match read_journal_file(&journal) {
        Ok(text) => text,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(Undo::default()),
        Err(e) => return Err(std::io::Error::new(e.kind(), format!("{}: {e}", journal.display()))),
    };
    let gone = |p: &Path| match std::fs::remove_file(p) {
        Err(e) if e.kind() != std::io::ErrorKind::NotFound => Err(std::io::Error::new(e.kind(), format!("{}: {e}", p.display()))),
        _ => Ok(()),
    };
    let entries = read_journal(&text, parent(first)).unwrap_or_default();
    let stands = entries.iter().map(Journaled::stands).collect::<std::io::Result<Vec<Stands>>>()?;
    // A kept copy that is gone (removed by hand), or replaced by something
    // else, can't be put back: the switch then stands as it is, as when
    // something changed since, rather than leave a journal no undo can
    // finish; each is reported, and what is there now is left alone.
    // Every kept copy is checked, whether its destination was switched or
    // not: an entry that took its place is never removed.
    let mut not_restored = Vec::new();
    let mut foreign = Vec::new();
    for (e, s) in entries.iter().zip(&stands) {
        let (Some(kept), r) = (&e.kept, e.restorable()?) else { continue };
        if *s == Stands::New && r != Restorable::Yes {
            not_restored.push(NotRestored { dst: e.dst.clone(), kept: kept.clone(), replaced: r == Restorable::Replaced });
        }
        if r == Restorable::Replaced {
            foreign.push(kept.clone());
        }
    }
    let mut undone = Vec::new();
    // 1. Put back, newest first, only when nothing changed since.
    if !stands.contains(&Stands::Changed) && not_restored.is_empty() {
        for (e, _) in entries.iter().zip(&stands).rev().filter(|(_, s)| **s == Stands::New) {
            match &e.kept {
                Some(kept) => std::fs::rename(kept, &e.dst).map_err(|err| std::io::Error::new(err.kind(), format!("{}: {err}", e.dst.display())))?,
                None => gone(&e.dst)?,
            }
            undone.push(e.dst.clone());
        }
        // On disk before the copies go; otherwise the journal stays and
        // the next undo finishes it.
        sync_folder(parent(first))?;
    }
    // 2. The leftovers: staged files and copies nothing needs any more
    // (never an entry that took a kept copy's place).
    for e in &entries {
        // Only the very file it staged: anything else there now stays.
        if entry_identity(&e.staged)?.as_deref() == Some(e.new.as_str()) {
            gone(&e.staged)?;
        }
        if let Some(kept) = e.kept.as_ref().filter(|k| !foreign.contains(k)) {
            gone(kept)?;
        }
    }
    // 3. The journal, last. Its removal is synced where it can be; a
    // journal a power loss brings back finds every file as it is now and
    // nothing of its own left, so undoing it again only removes it.
    std::fs::remove_file(&journal).map_err(|e| std::io::Error::new(e.kind(), format!("{}: {e}", journal.display())))?;
    let _ = sync_folder(parent(first));
    // With another writer's newer state standing, the switch was meant to
    // stand: nothing is reported as missing.
    if stands.contains(&Stands::Changed) {
        not_restored.clear();
    }
    Ok(Undo { restored: undone, not_restored })
}

/// Suffix of a file being staged next to its final name.
const STAGED_SUFFIX: &str = ".new";
/// Suffix of a replaced file kept until an install completes.
const KEPT_SUFFIX: &str = ".replaced";
/// Random letters and digits in a kept copy's name ([`keep`]).
const KEPT_RAND: usize = 6;

fn parent(path: &Path) -> &Path {
    path.parent().filter(|p| !p.as_os_str().is_empty()).unwrap_or(Path::new("."))
}

/// `.<name>.`: staging and kept files are hidden and named after their file.
fn hidden_prefix(path: &Path) -> String {
    format!(".{}.", path.file_name().unwrap_or_default().to_string_lossy())
}

/// `file` kept under a name of its own beside it (a hard link, or a copy
/// where links aren't possible), removed when dropped unless it is put back.
fn keep(file: &Path) -> std::io::Result<tempfile::TempPath> {
    keep_with(file, true)
}

/// [`keep`]; `hard_link: false` takes the fallback a filesystem without
/// hard links takes (tests). A link is kept as a link to the same target
/// (dangling or not), never as a copy of what it leads to.
fn keep_with(file: &Path, hard_link: bool) -> std::io::Result<tempfile::TempPath> {
    let link = |path: &Path| if hard_link { std::fs::hard_link(file, path) } else { Err(std::io::Error::from(std::io::ErrorKind::Unsupported)) };
    let kept = tempfile::Builder::new().prefix(&hidden_prefix(file)).suffix(KEPT_SUFFIX).rand_bytes(KEPT_RAND).make_in(parent(file), |path| match link(path) {
        // Taken: another name is tried.
        Err(e) if e.kind() == std::io::ErrorKind::AlreadyExists => Err(e),
        Err(_) if file.symlink_metadata()?.file_type().is_symlink() => std::os::unix::fs::symlink(std::fs::read_link(file)?, path),
        Err(_) => {
            // Only a regular file is copied, opened without waiting (a
            // FIFO there would never answer): anything else is an error.
            let mut source = open_regular(file)?;
            let mut out = std::fs::OpenOptions::new().write(true).create_new(true).open(path)?;
            let copied = (|| {
                std::io::copy(&mut source, &mut out)?;
                out.set_permissions(source.metadata()?.permissions())?;
                // On disk before the journal that names it is: a crash
                // never leaves a short copy to put back.
                out.sync_all()
            })();
            if copied.is_err() {
                let _ = std::fs::remove_file(path);
            }
            copied
        }
        Ok(()) => Ok(()),
    })?;
    Ok(kept.into_temp_path())
}

/// The regular file at `path`, opened for reading without waiting on it
/// (`O_NONBLOCK`, which makes no difference to reading a regular file):
/// anything else there (a FIFO with no writer, a device, a folder) is an
/// error, and is never read.
pub(crate) fn open_regular(path: &Path) -> std::io::Result<std::fs::File> {
    use std::os::unix::fs::OpenOptionsExt as _;
    let file = std::fs::OpenOptions::new().read(true).custom_flags(libc::O_NONBLOCK).open(path)?;
    if file.metadata()?.is_file() {
        Ok(file)
    } else {
        Err(std::io::Error::new(std::io::ErrorKind::InvalidInput, mandara_i18n::tf("{path} isn't a regular file", &[("path", &path.display())])))
    }
}

/// Whether two paths are the same file.
pub fn same_file(a: &Path, b: &Path) -> bool {
    matches!((std::fs::canonicalize(a), std::fs::canonicalize(b)), (Ok(x), Ok(y)) if x == y)
}

/// What an uninstalled drop-in is replaced with: a comment in its own
/// syntax. Emptied rather than deleted, because Niri before 26.04 refuses a
/// config whose include file is missing.
pub fn emptied_dropin(file: &str) -> String {
    let comment = if file.ends_with(".kdl") {
        "//"
    } else if file.ends_with(".lua") {
        "--"
    } else {
        "#"
    };
    format!("{comment} Mandara Shell was uninstalled; reinstall it and run: mandara setup\n")
}

/// Whether `dir` is a Mandara source checkout.
pub fn is_checkout(dir: &Path) -> bool {
    std::fs::read_to_string(dir.join("Cargo.toml")).is_ok_and(|t| t.contains("crates/mandara-app"))
}

/// The checkout a cargo-built binary came from (`<root>/target/<profile>/
/// mandara` or `<root>/target/<triple>/<profile>/mandara`).
pub fn checkout_of(exe: &Path) -> Option<PathBuf> {
    exe.ancestors().skip(1).take(4).find(|d| d.file_name().is_some_and(|n| n == "target")).and_then(Path::parent).filter(|d| is_checkout(d)).map(Path::to_path_buf)
}

/// SHA-256 of every Studio icon earlier releases installed (the shoreline
/// mark). Only these are replaced; an icon the user put there is kept.
const SHIPPED_ICONS: &[&str] = &["7f18b7d0abae5b92464d5c52867434d829b4b61895632e56e55998fac72243bf"];

/// Replaces the Studio icon an earlier `mandara install` put at `icon`
/// with this build's (a new logo), so self-updated installs show it too:
/// the updater only swaps the binary. Nothing happens when no icon is
/// installed there (package-managed installs keep theirs) or when it isn't
/// one Mandara shipped (a customized icon stays).
pub fn refresh_installed_icon(icon: &Path) -> std::io::Result<bool> {
    match std::fs::read(icon) {
        Ok(old) if old != ICON_SVG && SHIPPED_ICONS.contains(&mandara_delta::sha256_hex(&old).as_str()) => {
            // Per process: two shells starting at once never share a half-written file.
            let tmp = icon.with_extension(format!("svg.{}.new", std::process::id()));
            std::fs::write(&tmp, ICON_SVG)?;
            std::fs::rename(&tmp, icon)?;
            Ok(true)
        }
        Ok(_) => Ok(false),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(false),
        Err(e) => Err(e),
    }
}

/// SHA-256 of every desktop entry earlier releases installed, with its
/// `Exec=` as packaged. Only these are replaced; one the user edited stays.
const SHIPPED_ENTRIES: &[&str] = &["06fa335da07915bcc45aea9141fc9fd9d123f6f6608c7f1edfc6965f3efd637d"];

/// Replaces the Studio desktop entry an earlier `mandara install` put at
/// `entry` with this build's, for the binary it starts, so self-updated
/// installs get the actions too: the updater only swaps the binary. As with
/// [`refresh_installed_icon`], a missing or edited entry is left alone.
pub fn refresh_installed_entry(entry: &Path) -> std::io::Result<bool> {
    let old = match std::fs::read_to_string(entry) {
        Ok(old) => old,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(false),
        Err(e) => return Err(e),
    };
    // The path as earlier releases wrote it: whole, never quoted.
    let Some(binary) = old.lines().find_map(|l| l.strip_prefix("Exec=")?.strip_suffix(" studio")) else { return Ok(false) };
    let packaged = old.replacen(&format!("Exec={binary} studio"), &format!("{EXEC_PREFIX} studio"), 1);
    // One program, spaces in its path included, not a command around it.
    let program = Path::new(binary);
    let ours = program.is_absolute() && program.file_name().is_some_and(|name| name == BINARY) && program.is_file();
    if !ours || !SHIPPED_ENTRIES.contains(&mandara_delta::sha256_hex(packaged.as_bytes()).as_str()) {
        return Ok(false);
    }
    let tmp = entry.with_extension(format!("desktop.{}.new", std::process::id()));
    std::fs::write(&tmp, desktop_entry(DESKTOP_ENTRY, program))?;
    // Edited since it was read: the edit stays.
    if std::fs::read_to_string(entry).ok().as_ref() != Some(&old) {
        std::fs::remove_file(&tmp)?;
        return Ok(false);
    }
    std::fs::rename(&tmp, entry)?;
    Ok(true)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn an_earlier_releases_menu_entry_gets_the_actions() {
        let shipped = include_str!("../tests/fixtures/studio-entry-first.desktop");
        assert!(SHIPPED_ENTRIES.contains(&mandara_delta::sha256_hex(shipped.as_bytes()).as_str()));
        let dir = tempfile::tempdir().unwrap();
        let entry = dir.path().join(DESKTOP_FILE);
        assert!(!refresh_installed_entry(&entry).unwrap() && !entry.exists());
        for prefix in [".local", "My Apps"] {
            let bin = dir.path().join(prefix).join("bin");
            std::fs::create_dir_all(&bin).unwrap();
            std::fs::write(bin.join(BINARY), "").unwrap();
            let binary = bin.join(BINARY).display().to_string();
            // A command around it, or a program that isn't there: stays.
            for exec in [format!("/usr/bin/env QT_QPA_PLATFORM=wayland {binary}"), "/nowhere/mandara".into()] {
                let edited = shipped.replace(EXEC_PREFIX, &format!("Exec={exec}"));
                std::fs::write(&entry, &edited).unwrap();
                assert!(!refresh_installed_entry(&entry).unwrap(), "{exec}");
                assert_eq!(std::fs::read_to_string(&entry).unwrap(), edited);
            }
            let old = shipped.replace(EXEC_PREFIX, &format!("Exec={binary}"));
            // Edited by hand: stays.
            let edited = format!("{old}NoDisplay=true\n");
            std::fs::write(&entry, &edited).unwrap();
            assert!(!refresh_installed_entry(&entry).unwrap());
            assert_eq!(std::fs::read_to_string(&entry).unwrap(), edited);
            std::fs::write(&entry, old).unwrap();
            assert!(refresh_installed_entry(&entry).unwrap());
            assert_eq!(std::fs::read_to_string(&entry).unwrap(), desktop_entry(DESKTOP_ENTRY, Path::new(&binary)));
            assert!(!refresh_installed_entry(&entry).unwrap());
        }
    }

    #[test]
    fn a_program_is_written_whole_in_small_pieces() {
        #[derive(Default)]
        struct Pieces(Vec<Vec<u8>>);
        impl std::io::Write for Pieces {
            fn write(&mut self, bytes: &[u8]) -> std::io::Result<usize> {
                self.0.push(bytes.to_vec());
                Ok(bytes.len())
            }
            fn flush(&mut self) -> std::io::Result<()> {
                Ok(())
            }
        }
        let program: Vec<u8> = (0..PROGRAM_PIECE * 2 + 7).map(|n| (n % 251) as u8).collect();
        let mut out = Pieces::default();
        write_program(&mut out, &program).unwrap();
        assert_eq!(out.0.iter().map(Vec::len).collect::<Vec<_>>(), [PROGRAM_PIECE, PROGRAM_PIECE, 7]);
        assert_eq!(out.0.concat(), program);
        write_program(&mut Pieces::default(), &[]).unwrap();
    }

    #[test]
    fn paths_follow_prefix_and_xdg() {
        let home = Path::new("/home/u");
        let p = Paths::new(None, home, |_| None);
        assert_eq!(p.binary(), Path::new("/home/u/.local/bin/mandara"));
        assert_eq!(p.desktop_entry(), Path::new("/home/u/.local/share/applications/org.mandara.studio.desktop"));
        assert_eq!(p.icon(), Path::new("/home/u/.local/share/icons/hicolor/scalable/apps/org.mandara.studio.svg"));
        assert_eq!(p.generated(), Path::new("/home/u/.config/mandara/generated"));
        let p = Paths::new(Some(Path::new("/opt/m")), home, |k| match k {
            "XDG_DATA_HOME" => Some("/d".into()),
            "XDG_CONFIG_HOME" => Some("relative/ignored".into()),
            _ => None,
        });
        assert_eq!(p.bin_dir, Path::new("/opt/m/bin"));
        assert_eq!(p.data_dir, Path::new("/d"));
        assert_eq!(p.config_dir, Path::new("/home/u/.config"));
        assert!(p.dirs().contains(&PathBuf::from("/d/mandara/plugins-dev")));
    }

    #[test]
    fn desktop_entry_points_at_the_installed_binary() {
        let out = desktop_entry(DESKTOP_ENTRY, Path::new("/home/u/.local/bin/mandara"));
        assert!(out.contains("\nExec=/home/u/.local/bin/mandara studio\n"), "{out}");
        assert!(!out.contains("Exec=mandara"));
        // The actions other desktops bind keys to start the same binary.
        assert!(out.contains("\nExec=/home/u/.local/bin/mandara msg launcher toggle\n"), "{out}");
        let spaced = desktop_entry(DESKTOP_ENTRY, Path::new("/home/u/My Apps/bin/mandara"));
        assert!(spaced.contains("\nExec=\"/home/u/My Apps/bin/mandara\" studio\n"), "{spaced}");
        assert!(spaced.contains("\nExec=\"/home/u/My Apps/bin/mandara\" msg lock\n"), "{spaced}");
        assert_eq!(out.lines().count(), DESKTOP_ENTRY.lines().count());
        assert!(out.contains("Name[ar]=ستوديو المندرة"));
        assert!(out.starts_with("[Desktop Entry]\n"));
        assert_eq!(desktop_entry("Exec=mandara x", Path::new("/b/mandara")), "Exec=/b/mandara x");
        assert!(ICON_SVG.starts_with(b"<svg") || ICON_SVG.starts_with(b"<?xml"));
    }

    #[test]
    fn binary_is_replaced_atomically() {
        use std::os::unix::fs::PermissionsExt as _;
        let dir = tempfile::tempdir().unwrap();
        let (src, dst) = (dir.path().join("src"), dir.path().join("mandara"));
        std::fs::write(&src, b"new").unwrap();
        std::fs::write(&dst, b"old").unwrap();
        install_binary(&src, &dst).unwrap();
        assert_eq!(std::fs::read(&dst).unwrap(), b"new");
        assert_eq!(std::fs::metadata(&dst).unwrap().permissions().mode() & 0o777, 0o755);
        assert_eq!(names(dir.path()), ["mandara", "src"], "no staging or kept file is left behind");
        // Installing the installed binary over itself is a no-op.
        install_binary(&dst, &dst).unwrap();
        assert_eq!(std::fs::read(&dst).unwrap(), b"new");
    }

    fn names(dir: &Path) -> Vec<String> {
        let mut names: Vec<String> = std::fs::read_dir(dir).unwrap().map(|e| e.unwrap().file_name().to_string_lossy().into_owned()).collect();
        names.sort();
        names
    }

    /// A shell and its companion are switched together: when the companion
    /// can't be written, the shell already switched is put back, and no
    /// staging or kept file is left.
    #[test]
    fn binaries_are_installed_all_or_none() {
        let dir = tempfile::tempdir().unwrap();
        let (bin, companions) = (dir.path().join("bin"), dir.path().join("companions"));
        let src = dir.path().join("src");
        for d in [&bin, &companions, &src] {
            std::fs::create_dir(d).unwrap();
        }
        let (shell, agent) = (bin.join("mandara"), companions.join("mandara-agent"));
        let (new_shell, new_agent) = (src.join("mandara"), src.join("mandara-agent"));
        std::fs::write(&new_shell, b"shell 2").unwrap();
        std::fs::write(&new_agent, b"agent 2").unwrap();
        // A fresh install: both appear.
        install_binaries(&[(&new_shell, &shell), (&new_agent, &agent)]).unwrap();
        assert_eq!((std::fs::read(&shell).unwrap(), std::fs::read(&agent).unwrap()), (b"shell 2".to_vec(), b"agent 2".to_vec()));
        std::fs::write(&shell, b"shell 1").unwrap();
        std::fs::write(&agent, b"agent 1").unwrap();
        // The agent's place is taken by a folder once the shell switched:
        // its rename fails, the shell is put back and no journal is left.
        let block_agent = |dst: &Path| {
            if dst == shell {
                std::fs::remove_file(&agent).unwrap();
                std::fs::create_dir(&agent).unwrap();
                std::fs::write(agent.join("x"), b"").unwrap();
            }
        };
        let failed = finish(prepare(&[(&new_shell, &shell), (&new_agent, &agent)]).unwrap(), &mut |dst| block_agent(dst)).unwrap_err();
        assert_eq!(failed.path, agent);
        assert!(failed.unrestored.is_empty(), "{failed:?}");
        assert_eq!(std::fs::read(&shell).unwrap(), b"shell 1");
        assert!(!interrupted(&shell));
        assert_eq!(names(&bin), ["mandara"]);
        // A shell that wasn't there before is removed again.
        std::fs::remove_dir_all(&agent).unwrap();
        std::fs::write(&agent, b"agent 1").unwrap();
        std::fs::remove_file(&shell).unwrap();
        assert!(finish(prepare(&[(&new_shell, &shell), (&new_agent, &agent)]).unwrap(), &mut |dst| block_agent(dst)).is_err());
        assert!(!shell.exists() && !interrupted(&shell));
        assert!(names(&bin).is_empty(), "{:?}", names(&bin));
        std::fs::remove_dir_all(&agent).unwrap();
        std::fs::write(&agent, b"agent 1").unwrap();
        // A destination that can't be kept (a folder): nothing is switched.
        let blocked = companions.join("blocked");
        std::fs::create_dir(&blocked).unwrap();
        std::fs::write(blocked.join("x"), b"").unwrap();
        std::fs::write(&shell, b"shell 1").unwrap();
        let failed = install_binaries(&[(&new_shell, &shell), (&new_agent, &blocked)]).unwrap_err();
        assert_eq!(failed.path, blocked);
        assert_eq!(std::fs::read(&shell).unwrap(), b"shell 1");
        // A source that can't be read: nothing is switched.
        let failed = install_binaries(&[(&new_shell, &shell), (&src.join("absent"), &agent)]).unwrap_err();
        assert_eq!(failed.path, agent);
        assert_eq!((std::fs::read(&shell).unwrap(), std::fs::read(&agent).unwrap()), (b"shell 1".to_vec(), b"agent 1".to_vec()));
        assert_eq!(names(&bin), ["mandara"]);
        assert_eq!(names(&companions), ["blocked", "mandara-agent"]);
    }

    /// A switched file that can't be put back (its folder became read-only)
    /// is reported with the first error, and the file it replaced is kept
    /// and named; a new file that can't be removed again is reported too.
    /// Its journal stays, so the next install finishes the job.
    #[test]
    fn failed_recoveries_are_reported_and_keep_the_saved_file() {
        use std::os::unix::fs::PermissionsExt as _;
        let dir = tempfile::tempdir().unwrap();
        let (bin, src) = (dir.path().join("bin"), dir.path().join("src"));
        for d in [&bin, &src] {
            std::fs::create_dir(d).unwrap();
        }
        let (shell, agent, new_shell, new_agent) = (bin.join("mandara"), bin.join("mandara-agent"), src.join("mandara"), src.join("mandara-agent"));
        std::fs::write(&new_shell, b"shell 2").unwrap();
        std::fs::write(&new_agent, b"agent 2").unwrap();
        std::fs::write(&agent, b"agent 1").unwrap();
        let read_only = |dir: &Path, yes: bool| std::fs::set_permissions(dir, std::fs::Permissions::from_mode(if yes { 0o555 } else { 0o755 })).unwrap();
        // Root writes into read-only folders: nothing would fail to recover.
        read_only(&bin, true);
        let privileged = std::fs::write(bin.join("probe"), b"").is_ok();
        read_only(&bin, false);
        if privileged {
            return;
        }
        for existed in [true, false] {
            if existed {
                std::fs::write(&shell, b"shell 1").unwrap();
            }
            let switch = prepare(&[(&new_shell, &shell), (&new_agent, &agent)]).unwrap();
            let failed = finish(switch, &mut |dst| {
                if dst == shell {
                    read_only(&bin, true);
                }
            })
            .unwrap_err();
            read_only(&bin, false);
            assert_eq!(failed.path, agent, "the first error is the companion's");
            let [lost] = failed.unrestored.as_slice() else { panic!("{failed:?}") };
            assert_eq!(lost.path, shell);
            assert_eq!(lost.error.kind(), std::io::ErrorKind::PermissionDenied, "{lost:?}");
            assert_eq!(std::fs::read(&shell).unwrap(), b"shell 2", "the switch stays as it is");
            assert_eq!(std::fs::read(&agent).unwrap(), b"agent 1");
            match &lost.kept {
                Some(kept) => {
                    assert!(existed);
                    assert_eq!(std::fs::read(kept).unwrap(), b"shell 1", "the replaced shell is kept");
                    assert!(kept.starts_with(&bin));
                }
                None => assert!(!existed),
            }
            // The journal couldn't go either: the next install puts the
            // shell back and leaves nothing behind.
            assert!(interrupted(&shell));
            assert_eq!(undo_interrupted(&shell).unwrap().restored, std::slice::from_ref(&shell));
            if existed {
                assert_eq!(std::fs::read(&shell).unwrap(), b"shell 1");
                std::fs::remove_file(&shell).unwrap();
            } else {
                assert!(!shell.exists());
            }
            assert_eq!(names(&bin), ["mandara-agent"]);
            assert_eq!(std::fs::read(&agent).unwrap(), b"agent 1");
        }
    }

    /// An install stopped between its renames (killed: nothing of its own
    /// runs) leaves the new shell beside the old companion; the next one
    /// undoes it, so the pair matches again, and leaves nothing behind.
    /// Undoing twice changes nothing more.
    #[test]
    fn an_install_stopped_between_its_renames_is_undone_by_the_next() {
        let dir = tempfile::tempdir().unwrap();
        let (bin, src) = (dir.path().join("bin"), dir.path().join("src"));
        for d in [&bin, &src] {
            std::fs::create_dir(d).unwrap();
        }
        let (shell, agent, new_shell, new_agent) = (bin.join("mandara"), bin.join("mandara-agent"), src.join("mandara"), src.join("mandara-agent"));
        std::fs::write(&new_shell, b"shell 2").unwrap();
        std::fs::write(&new_agent, b"agent 2").unwrap();
        let stop_after_first = |shell_existed: bool| {
            if shell_existed {
                std::fs::write(&shell, b"shell 1").unwrap();
            }
            std::fs::write(&agent, b"agent 1").unwrap();
            let switch = prepare(&[(&new_shell, &shell), (&new_agent, &agent)]).unwrap();
            let (staged, dst, _) = &switch.entries[0];
            std::fs::rename(staged, dst).unwrap();
            // Killed here: no destructor runs.
            std::mem::forget(switch);
            assert_eq!(std::fs::read(&shell).unwrap(), b"shell 2");
            assert_eq!(std::fs::read(&agent).unwrap(), b"agent 1");
            assert!(interrupted(&shell));
        };
        stop_after_first(true);
        assert_eq!(undo_interrupted(&shell).unwrap().restored, std::slice::from_ref(&shell));
        assert_eq!((std::fs::read(&shell).unwrap(), std::fs::read(&agent).unwrap()), (b"shell 1".to_vec(), b"agent 1".to_vec()));
        assert_eq!(names(&bin), ["mandara", "mandara-agent"], "no staged, kept or journal file is left");
        assert_eq!(undo_interrupted(&shell).unwrap().restored, Vec::<PathBuf>::new());
        // A fresh install: the shell it added goes again.
        std::fs::remove_file(&shell).unwrap();
        stop_after_first(false);
        assert_eq!(undo_interrupted(&shell).unwrap().restored, std::slice::from_ref(&shell));
        assert!(!shell.exists());
        assert_eq!(names(&bin), ["mandara-agent"]);
        // Something replaced the shell since (an update): that stands, and
        // only the leftovers go.
        stop_after_first(true);
        std::fs::write(bin.join("update"), b"shell 3").unwrap();
        std::fs::rename(bin.join("update"), &shell).unwrap();
        assert_eq!(undo_interrupted(&shell).unwrap().restored, Vec::<PathBuf>::new());
        assert_eq!((std::fs::read(&shell).unwrap(), std::fs::read(&agent).unwrap()), (b"shell 3".to_vec(), b"agent 1".to_vec()));
        assert_eq!(names(&bin), ["mandara", "mandara-agent"]);
        // A completed install leaves no journal; an unreadable one is removed.
        install_binaries(&[(&new_shell, &shell), (&new_agent, &agent)]).unwrap();
        assert!(!interrupted(&shell));
        assert_eq!(names(&bin), ["mandara", "mandara-agent"]);
        std::fs::write(journal_path(&shell), b"something else").unwrap();
        assert_eq!(undo_interrupted(&shell).unwrap().restored, Vec::<PathBuf>::new());
        assert!(!interrupted(&shell));
        // One naming anything but a file in its folder is never acted on
        // (read as one, it would remove that file as a new one it added).
        let outside = src.join("mandara");
        let hex = |p: &Path| mandara_version::companions::encode_path(p);
        let id = hex(Path::new(&mandara_version::companions::identity(&outside).unwrap()));
        for named in [outside.clone(), Path::new("../src/mandara").to_path_buf()] {
            std::fs::write(journal_path(&shell), format!("{JOURNAL_HEADER}\n{} {} - {id} - -\n", hex(&named), hex(Path::new(".gone")))).unwrap();
            assert_eq!(undo_interrupted(&shell).unwrap().restored, Vec::<PathBuf>::new());
            assert!(!interrupted(&shell) && outside.is_file());
        }
        // The journal goes beside the first destination given, even one
        // already in place, where the next install looks for it.
        let other = bin.join("mandara-other");
        let switch = prepare(&[(&shell, &shell), (&new_agent, &agent), (&new_shell, &other)]).unwrap();
        assert!(interrupted(&shell) && !interrupted(&agent));
        finish(switch, &mut |_| {}).unwrap();
        assert!(!interrupted(&shell));
        assert_eq!(names(&bin), ["mandara", "mandara-agent", "mandara-other"]);
        assert_eq!((std::fs::read(&shell).unwrap(), std::fs::read(&agent).unwrap()), (b"shell 2".to_vec(), b"agent 2".to_vec()));
    }

    /// An undo that stopped halfway (after putting one file back) finishes
    /// when run again: what it already put back counts as undone.
    #[test]
    fn an_undo_stopped_halfway_finishes_when_run_again() {
        let dir = tempfile::tempdir().unwrap();
        let (bin, src) = (dir.path().join("bin"), dir.path().join("src"));
        for d in [&bin, &src] {
            std::fs::create_dir(d).unwrap();
        }
        let (shell, agent, new_shell, new_agent) = (bin.join("mandara"), bin.join("mandara-agent"), src.join("mandara"), src.join("mandara-agent"));
        for (path, bytes) in [(&shell, b"shell 1"), (&agent, b"agent 1"), (&new_shell, b"shell 2"), (&new_agent, b"agent 2")] {
            std::fs::write(path, bytes).unwrap();
        }
        let switch = prepare(&[(&new_shell, &shell), (&new_agent, &agent)]).unwrap();
        for (staged, dst, _) in &switch.entries {
            std::fs::rename(staged, dst).unwrap();
        }
        // Killed after both renames, before the journal went; then an undo
        // put the agent back and was killed too.
        let agent_kept = switch.entries[1].2.as_deref().unwrap().to_path_buf();
        std::mem::forget(switch);
        std::fs::rename(&agent_kept, &agent).unwrap();
        assert_eq!(undo_interrupted(&shell).unwrap().restored, std::slice::from_ref(&shell));
        assert_eq!((std::fs::read(&shell).unwrap(), std::fs::read(&agent).unwrap()), (b"shell 1".to_vec(), b"agent 1".to_vec()));
        assert_eq!(names(&bin), ["mandara", "mandara-agent"]);
    }

    /// Stops a switch of `shell` and `agent` (in `bin`) right after the
    /// shell's rename, as a kill would: nothing of its own runs after.
    fn stopped_after_the_shell(src: &Path, shell: &Path, agent: &Path) {
        let (new_shell, new_agent) = (src.join("mandara"), src.join("mandara-agent"));
        let switch = prepare(&[(&new_shell, shell), (&new_agent, agent)]).unwrap();
        let (staged, dst, _) = &switch.entries[0];
        std::fs::rename(staged, dst).unwrap();
        std::mem::forget(switch);
    }

    /// A fresh pair of folders: `bin` with shell 1 and agent 1, `src` with
    /// shell 2 and agent 2.
    fn pair_fixture() -> (tempfile::TempDir, PathBuf, PathBuf) {
        let dir = tempfile::tempdir().unwrap();
        let (bin, src) = (dir.path().join("bin"), dir.path().join("src"));
        for d in [&bin, &src] {
            std::fs::create_dir(d).unwrap();
        }
        for (path, bytes) in [(bin.join("mandara"), b"shell 1"), (bin.join("mandara-agent"), b"agent 1"), (src.join("mandara"), b"shell 2"), (src.join("mandara-agent"), b"agent 2")] {
            std::fs::write(path, bytes).unwrap();
        }
        (dir, bin, src)
    }

    /// The same folder reached another way (a linked prefix) finds the
    /// same journal and undoes it: the journal names files, not the folder.
    #[test]
    fn a_stopped_switch_is_undone_through_another_spelling_of_its_folder() {
        let (dir, bin, src) = pair_fixture();
        stopped_after_the_shell(&src, &bin.join("mandara"), &bin.join("mandara-agent"));
        let alias = dir.path().join("alias");
        std::os::unix::fs::symlink(&bin, &alias).unwrap();
        let shell = alias.join("mandara");
        assert!(interrupted(&shell));
        assert_eq!(undo_interrupted(&shell).unwrap().restored, std::slice::from_ref(&shell));
        assert_eq!((std::fs::read(bin.join("mandara")).unwrap(), std::fs::read(bin.join("mandara-agent")).unwrap()), (b"shell 1".to_vec(), b"agent 1".to_vec()));
        assert_eq!(names(&bin), ["mandara", "mandara-agent"]);
    }

    /// A destination the switch never reached, changed since by another
    /// writer (a companion installed beside the new shell): that pair
    /// stands, nothing is put back, and only the leftovers go.
    #[test]
    fn a_destination_changed_since_keeps_the_newer_pair() {
        let (_dir, bin, src) = pair_fixture();
        let (shell, agent) = (bin.join("mandara"), bin.join("mandara-agent"));
        stopped_after_the_shell(&src, &shell, &agent);
        std::fs::write(bin.join("agent-b"), b"agent 2 from elsewhere").unwrap();
        std::fs::rename(bin.join("agent-b"), &agent).unwrap();
        assert_eq!(undo_interrupted(&shell).unwrap().restored, Vec::<PathBuf>::new());
        assert_eq!((std::fs::read(&shell).unwrap(), std::fs::read(&agent).unwrap()), (b"shell 2".to_vec(), b"agent 2 from elsewhere".to_vec()));
        assert_eq!(names(&bin), ["mandara", "mandara-agent"]);
    }

    /// An undo stopped while it removed leftovers (here: the agent's
    /// staged file gone, its kept copy still there) still puts the shell
    /// back when run again: where each file stands decides, not which
    /// leftovers remain.
    #[test]
    fn an_undo_stopped_among_its_leftovers_still_puts_the_shell_back() {
        let (_dir, bin, src) = pair_fixture();
        let (shell, agent) = (bin.join("mandara"), bin.join("mandara-agent"));
        stopped_after_the_shell(&src, &shell, &agent);
        let staged_agent = names(&bin).into_iter().find(|n| n.starts_with(".mandara-agent.") && n.ends_with(STAGED_SUFFIX)).unwrap();
        std::fs::remove_file(bin.join(staged_agent)).unwrap();
        assert_eq!(undo_interrupted(&shell).unwrap().restored, std::slice::from_ref(&shell));
        assert_eq!((std::fs::read(&shell).unwrap(), std::fs::read(&agent).unwrap()), (b"shell 1".to_vec(), b"agent 1".to_vec()));
        assert_eq!(names(&bin), ["mandara", "mandara-agent"]);
    }

    /// The record of a switch still to be undone is never written over:
    /// a second switch changes nothing until the first is undone.
    #[test]
    fn a_switch_never_writes_over_one_still_to_be_undone() {
        let (_dir, bin, src) = pair_fixture();
        let (shell, agent) = (bin.join("mandara"), bin.join("mandara-agent"));
        stopped_after_the_shell(&src, &shell, &agent);
        let journal = std::fs::read(journal_path(&shell)).unwrap();
        let other = src.join("other");
        std::fs::write(&other, b"shell 3").unwrap();
        let failed = install_binaries(&[(&other, &shell), (&src.join("mandara-agent"), &agent)]).unwrap_err();
        assert_eq!((failed.path, failed.error.kind()), (journal_path(&shell), std::io::ErrorKind::AlreadyExists));
        assert_eq!(std::fs::read(journal_path(&shell)).unwrap(), journal);
        assert_eq!(std::fs::read(&shell).unwrap(), b"shell 2");
        assert_eq!(undo_interrupted(&shell).unwrap().restored, std::slice::from_ref(&shell));
        assert_eq!(std::fs::read(&shell).unwrap(), b"shell 1");
    }

    /// What is copied is the source the check accepted, even when its
    /// path names another file by the time it is copied; a refused source
    /// changes nothing.
    #[test]
    fn the_checked_source_is_the_one_copied() {
        use mandara_version::companions::identity_of;
        let (_dir, bin, src) = pair_fixture();
        let (shell, agent) = (bin.join("mandara"), bin.join("mandara-agent"));
        let (new_shell, new_agent) = (src.join("mandara"), src.join("mandara-agent"));
        let checked = identity_of(&std::fs::metadata(&new_shell).unwrap());
        let replace = |path: &Path, bytes: &[u8]| {
            std::fs::write(src.join("swap"), bytes).unwrap();
            std::fs::rename(src.join("swap"), path).unwrap();
        };
        let only = |path: &Path, file: &std::fs::File| {
            if path == new_shell && identity_of(&file.metadata()?) != checked {
                return Err(std::io::Error::other("changed after it was checked"));
            }
            // Replaced right after the check: the open file is copied.
            if path == new_shell {
                replace(&new_shell, b"shell 3");
            }
            Ok(())
        };
        install_checked(&[(&new_shell, &shell), (&new_agent, &agent)], &only).unwrap();
        assert_eq!(std::fs::read(&shell).unwrap(), b"shell 2");
        // Now the path holds shell 3, which the check refuses.
        let failed = install_checked(&[(&new_shell, &shell), (&new_agent, &agent)], &only).unwrap_err();
        assert_eq!(failed.path, shell);
        assert_eq!((std::fs::read(&shell).unwrap(), std::fs::read(&agent).unwrap()), (b"shell 2".to_vec(), b"agent 2".to_vec()));
        assert_eq!(names(&bin), ["mandara", "mandara-agent"]);
    }

    /// Both files switched, then the journal couldn't be removed (here a
    /// folder took its name): the install fails and keeps every replaced
    /// file, so once the journal can be read again the next install puts
    /// the previous pair back with them, instead of failing on copies
    /// that are gone.
    #[test]
    fn a_journal_that_cant_be_removed_keeps_the_replaced_files() {
        let (_dir, bin, src) = pair_fixture();
        let (shell, agent) = (bin.join("mandara"), bin.join("mandara-agent"));
        let switch = prepare(&[(&src.join("mandara"), &shell), (&src.join("mandara-agent"), &agent)]).unwrap();
        let journal = journal_path(&shell);
        let text = std::fs::read(&journal).unwrap();
        let failed = finish(switch, &mut |dst| {
            if dst == agent {
                std::fs::remove_file(&journal).unwrap();
                std::fs::create_dir(&journal).unwrap();
                std::fs::write(journal.join("x"), b"").unwrap();
            }
        })
        .unwrap_err();
        assert_eq!(failed.path, journal);
        assert!(failed.unrestored.is_empty(), "{failed:?}");
        assert!(failed.error.to_string().contains("record of the switch couldn't be removed"), "{}", failed.error);
        assert_eq!((std::fs::read(&shell).unwrap(), std::fs::read(&agent).unwrap()), (b"shell 2".to_vec(), b"agent 2".to_vec()));
        let kept: Vec<String> = names(&bin).into_iter().filter(|n| n.ends_with(KEPT_SUFFIX)).collect();
        assert_eq!(kept.len(), 2, "both replaced files are kept: {:?}", names(&bin));
        // The journal is readable again: the next install undoes the switch.
        std::fs::remove_dir_all(&journal).unwrap();
        std::fs::write(&journal, text).unwrap();
        let mut undone = undo_interrupted(&shell).unwrap().restored;
        undone.sort();
        assert_eq!(undone, [shell.clone(), agent.clone()]);
        assert_eq!((std::fs::read(&shell).unwrap(), std::fs::read(&agent).unwrap()), (b"shell 1".to_vec(), b"agent 1".to_vec()));
        assert_eq!(names(&bin), ["mandara", "mandara-agent"]);
    }

    /// Both files switched, but their folder couldn't be synced: the
    /// install fails and keeps the journal and every replaced file, so the
    /// next install puts the previous pair back (whatever of the switch a
    /// power loss kept). Synced, but the journal's removal couldn't be:
    /// the replaced files stay (a power loss may bring the journal back),
    /// and the next install that finds no journal removes them.
    #[test]
    fn a_switch_not_surely_on_disk_keeps_what_undoes_it() {
        let failing = |_: &Path| Err(std::io::Error::other("sync failed"));
        let (_dir, bin, src) = pair_fixture();
        let (shell, agent) = (bin.join("mandara"), bin.join("mandara-agent"));
        let switch = prepare(&[(&src.join("mandara"), &shell), (&src.join("mandara-agent"), &agent)]).unwrap();
        let failed = finish_synced(switch, &mut |_| {}, &failing).unwrap_err();
        assert!(failed.error.to_string().contains("couldn't be saved to disk for certain"), "{}", failed.error);
        assert!(interrupted(&shell));
        assert_eq!(names(&bin).iter().filter(|n| n.ends_with(KEPT_SUFFIX)).count(), 2, "{:?}", names(&bin));
        let mut undone = undo_interrupted(&shell).unwrap().restored;
        undone.sort();
        assert_eq!(undone, [shell.clone(), agent.clone()]);
        assert_eq!((std::fs::read(&shell).unwrap(), std::fs::read(&agent).unwrap()), (b"shell 1".to_vec(), b"agent 1".to_vec()));
        assert_eq!(names(&bin), ["mandara", "mandara-agent"]);
        // Only the sync after the journal's removal fails.
        let journal = journal_path(&shell);
        let last_fails = |_: &Path| if journal.exists() { Ok(()) } else { Err(std::io::Error::other("sync failed")) };
        let switch = prepare(&[(&src.join("mandara"), &shell), (&src.join("mandara-agent"), &agent)]).unwrap();
        let failed = finish_synced(switch, &mut |_| {}, &last_fails).unwrap_err();
        let said = failed.error.to_string();
        assert!(said.contains("the next install removes the copies kept to undo it") && !said.contains("couldn't be removed"), "{said}");
        assert!(!interrupted(&shell));
        assert_eq!(names(&bin).iter().filter(|n| n.ends_with(KEPT_SUFFIX)).count(), 2, "{:?}", names(&bin));
        // Nothing to undo: the next switch removes them first.
        std::fs::write(bin.join(".mandara.notes.replaced"), b"not ours").unwrap();
        install_binaries(&[(&src.join("mandara"), &shell), (&src.join("mandara-agent"), &agent)]).unwrap();
        assert_eq!(names(&bin), [".mandara.notes.replaced", "mandara", "mandara-agent"]);
    }

    /// One file switched (no journal) whose folder can't be synced: the
    /// install says so, without promising an undo, and keeps the replaced
    /// file until the next install clears it.
    #[test]
    fn a_single_switch_not_surely_on_disk_is_reported() {
        let failing = |_: &Path| Err(std::io::Error::other("sync failed"));
        let (_dir, bin, src) = pair_fixture();
        let shell = bin.join("mandara");
        let switch = prepare(&[(&src.join("mandara"), &shell)]).unwrap();
        let failed = finish_synced(switch, &mut |_| {}, &failing).unwrap_err();
        let said = failed.error.to_string();
        assert!(said.contains("couldn't be saved to disk for certain") && !said.contains("puts the previous files back"), "{said}");
        assert_eq!(failed.path, shell);
        assert_eq!(std::fs::read(&shell).unwrap(), b"shell 2");
        assert!(!interrupted(&shell));
        assert_eq!(names(&bin).iter().filter(|n| n.ends_with(KEPT_SUFFIX)).count(), 1, "{:?}", names(&bin));
        // The next install of it clears the copy.
        std::fs::write(src.join("mandara"), b"shell 3").unwrap();
        install_binaries(&[(&src.join("mandara"), &shell)]).unwrap();
        assert_eq!(names(&bin), ["mandara", "mandara-agent"]);
    }

    /// A source that is a FIFO (swapped in after it was looked at) is
    /// never waited on while the folder is locked: the install fails.
    #[test]
    fn a_fifo_source_is_never_waited_on() {
        let (_dir, bin, src) = pair_fixture();
        let fifo = src.join("mandara-agent");
        std::fs::remove_file(&fifo).unwrap();
        let c = std::ffi::CString::new(fifo.as_os_str().as_encoded_bytes()).unwrap();
        assert_eq!(unsafe { libc::mkfifo(c.as_ptr(), 0o600) }, 0);
        let (tx, rx) = std::sync::mpsc::channel();
        let (from, to) = (fifo.clone(), bin.join("mandara-agent"));
        std::thread::spawn(move || {
            let _ = tx.send(install_binaries(&[(&from, &to)]).map_err(|e| e.error.to_string()));
        });
        let result = rx.recv_timeout(std::time::Duration::from_secs(20)).unwrap_or_else(|_| {
            use std::os::unix::fs::OpenOptionsExt as _;
            drop(std::fs::OpenOptions::new().write(true).custom_flags(libc::O_NONBLOCK).open(&fifo));
            panic!("the install waited on the FIFO");
        });
        assert!(result.unwrap_err().contains("isn't a regular file"));
        assert_eq!(std::fs::read(bin.join("mandara-agent")).unwrap(), b"agent 1");
    }

    /// A recovery journal that isn't a regular file (a FIFO with no
    /// writer) is never read: listing its kept copies finds none, and the
    /// undo stops with an error at once, the FIFO left as it is.
    #[test]
    fn a_fifo_journal_is_never_waited_on() {
        use std::os::unix::fs::FileTypeExt as _;
        let (_dir, bin, _src) = pair_fixture();
        let shell = bin.join("mandara");
        let journal = journal_path(&shell);
        let c = std::ffi::CString::new(journal.as_os_str().as_encoded_bytes()).unwrap();
        assert_eq!(unsafe { libc::mkfifo(c.as_ptr(), 0o600) }, 0);
        assert!(interrupted(&shell));
        let (tx, rx) = std::sync::mpsc::channel();
        let first = shell.clone();
        std::thread::spawn(move || {
            let kept = kept_copies(&first);
            let _ = tx.send((kept, undo_interrupted(&first).map_err(|e| e.to_string())));
        });
        let (kept, undo) = rx.recv_timeout(std::time::Duration::from_secs(20)).unwrap_or_else(|_| {
            // Lets a waiting open go (it then reads nothing) before failing.
            use std::os::unix::fs::OpenOptionsExt as _;
            drop(std::fs::OpenOptions::new().write(true).custom_flags(libc::O_NONBLOCK).open(&journal));
            panic!("the journal FIFO was waited on");
        });
        assert!(kept.is_empty());
        assert!(undo.unwrap_err().contains("isn't a regular file"));
        assert!(journal.symlink_metadata().unwrap().file_type().is_fifo(), "left as it is");
        assert_eq!((std::fs::read(&shell).unwrap(), std::fs::read(bin.join("mandara-agent")).unwrap()), (b"shell 1".to_vec(), b"agent 1".to_vec()));
    }

    /// An entry that took the place of a staged file the switch never
    /// renamed stays, and doesn't stop the shell from being put back.
    #[test]
    fn a_replaced_staged_file_stays() {
        let (_dir, bin, src) = pair_fixture();
        let (shell, agent) = (bin.join("mandara"), bin.join("mandara-agent"));
        stopped_after_the_shell(&src, &shell, &agent);
        let name = names(&bin).into_iter().find(|n| n.starts_with(".mandara-agent.") && n.ends_with(STAGED_SUFFIX)).unwrap();
        let staged = bin.join(&name);
        std::fs::remove_file(&staged).unwrap();
        std::fs::write(&staged, b"something else").unwrap();
        assert_eq!(undo_interrupted(&shell).unwrap(), Undo { restored: vec![shell.clone()], not_restored: Vec::new() });
        assert_eq!((std::fs::read(&shell).unwrap(), std::fs::read(&agent).unwrap()), (b"shell 1".to_vec(), b"agent 1".to_vec()));
        assert_eq!(std::fs::read(&staged).unwrap(), b"something else");
        let mut want = vec!["mandara".to_string(), "mandara-agent".to_string(), name];
        want.sort();
        assert_eq!(names(&bin), want);
    }

    /// Where hard links aren't possible, a FIFO (no writer) is never
    /// copied, nor waited on: keeping it is an error.
    #[test]
    fn a_fifo_is_never_kept_by_copying() {
        let dir = tempfile::tempdir().unwrap();
        let fifo = dir.path().join("mandara-agent");
        let c = std::ffi::CString::new(fifo.as_os_str().as_encoded_bytes()).unwrap();
        assert_eq!(unsafe { libc::mkfifo(c.as_ptr(), 0o600) }, 0);
        let (tx, rx) = std::sync::mpsc::channel();
        let path = fifo.clone();
        std::thread::spawn(move || {
            let _ = tx.send(keep_with(&path, false).map(|_| ()).map_err(|e| e.to_string()));
        });
        let result = rx.recv_timeout(std::time::Duration::from_secs(20)).unwrap_or_else(|_| {
            use std::os::unix::fs::OpenOptionsExt as _;
            drop(std::fs::OpenOptions::new().write(true).custom_flags(libc::O_NONBLOCK).open(&fifo));
            panic!("keeping the FIFO waited on it");
        });
        assert!(result.unwrap_err().contains("isn't a regular file"));
        assert_eq!(names(dir.path()), ["mandara-agent"], "nothing is left behind");
    }

    /// A destination that is a link is recorded as the link itself: an
    /// agent that is a dangling link the switch never reached counts as
    /// unchanged, so the shell is put back, and the link stays as it was.
    /// So does a link to a file.
    #[test]
    fn an_unchanged_link_counts_as_unchanged_when_undoing() {
        for dangling in [true, false] {
            let (dir, bin, src) = pair_fixture();
            let (shell, agent) = (bin.join("mandara"), bin.join("mandara-agent"));
            std::fs::remove_file(&agent).unwrap();
            let target = dir.path().join("agent-elsewhere");
            if !dangling {
                std::fs::write(&target, b"agent 1").unwrap();
            }
            std::os::unix::fs::symlink(&target, &agent).unwrap();
            stopped_after_the_shell(&src, &shell, &agent);
            assert_eq!(undo_interrupted(&shell).unwrap().restored, std::slice::from_ref(&shell), "dangling: {dangling}");
            assert_eq!(std::fs::read(&shell).unwrap(), b"shell 1");
            assert_eq!(std::fs::read_link(&agent).unwrap(), target);
            assert_eq!(names(&bin), ["mandara", "mandara-agent"]);
        }
    }

    /// An absent entry, a dangling link and one that can't be looked at
    /// are told apart: the last is an error, never "nothing there", so an
    /// undo stops and keeps its journal.
    #[test]
    fn entries_are_identified_without_following_links() {
        use std::os::unix::fs::PermissionsExt as _;
        let dir = tempfile::tempdir().unwrap();
        let (file, link) = (dir.path().join("file"), dir.path().join("link"));
        assert_eq!(entry_identity(&file).unwrap(), None);
        std::os::unix::fs::symlink(&file, &link).unwrap();
        let dangling = entry_identity(&link).unwrap().unwrap();
        assert!(dangling.starts_with("link "), "{dangling}");
        std::fs::write(&file, b"x").unwrap();
        assert_eq!(entry_identity(&link).unwrap().unwrap(), dangling, "the link, not what it leads to");
        assert_eq!(entry_identity(&file).unwrap(), mandara_version::companions::identity(&file));
        // A folder that can't be searched: its entries can't be looked at.
        let closed = dir.path().join("closed");
        std::fs::create_dir(&closed).unwrap();
        std::fs::write(closed.join("mandara"), b"x").unwrap();
        std::fs::set_permissions(&closed, std::fs::Permissions::from_mode(0o600)).unwrap();
        let privileged = closed.join("mandara").symlink_metadata().is_ok();
        if !privileged {
            assert_eq!(entry_identity(&closed.join("mandara")).unwrap_err().kind(), std::io::ErrorKind::PermissionDenied);
            let e = Journaled { dst: closed.join("mandara"), staged: closed.join(".s"), kept: None, new: "new".into(), before: None, kept_id: None };
            assert!(e.stands().is_err(), "neither the new file nor nothing");
        }
        std::fs::set_permissions(&closed, std::fs::Permissions::from_mode(0o700)).unwrap();
    }

    /// A switched shell whose kept copy was removed by hand can't be put
    /// back: the undo leaves the switch as it is and retires the journal,
    /// instead of failing on every install from then on, and names the
    /// missing copy.
    #[test]
    fn an_undo_without_the_kept_copy_lets_the_switch_stand() {
        let (_dir, bin, src) = pair_fixture();
        let (shell, agent) = (bin.join("mandara"), bin.join("mandara-agent"));
        stopped_after_the_shell(&src, &shell, &agent);
        let kept = bin.join(names(&bin).into_iter().find(|n| n.starts_with(".mandara.") && n.ends_with(KEPT_SUFFIX)).unwrap());
        std::fs::remove_file(&kept).unwrap();
        let undo = undo_interrupted(&shell).unwrap();
        assert_eq!(undo, Undo { restored: Vec::new(), not_restored: vec![NotRestored { dst: shell.clone(), kept, replaced: false }] });
        assert!(!interrupted(&shell));
        assert_eq!((std::fs::read(&shell).unwrap(), std::fs::read(&agent).unwrap()), (b"shell 2".to_vec(), b"agent 1".to_vec()));
        assert_eq!(names(&bin), ["mandara", "mandara-agent"]);
    }

    /// A kept copy replaced by something else since is never put back over
    /// the live shell, nor removed: the switch stands, the entry stays where
    /// it is, and the undo names it.
    #[test]
    fn a_replaced_kept_copy_is_neither_put_back_nor_removed() {
        let (_dir, bin, src) = pair_fixture();
        let (shell, agent) = (bin.join("mandara"), bin.join("mandara-agent"));
        stopped_after_the_shell(&src, &shell, &agent);
        let name = names(&bin).into_iter().find(|n| n.starts_with(".mandara.") && n.ends_with(KEPT_SUFFIX)).unwrap();
        let kept = bin.join(&name);
        std::fs::remove_file(&kept).unwrap();
        std::fs::write(&kept, b"something else").unwrap();
        let undo = undo_interrupted(&shell).unwrap();
        assert_eq!(undo, Undo { restored: Vec::new(), not_restored: vec![NotRestored { dst: shell.clone(), kept: kept.clone(), replaced: true }] });
        assert!(!interrupted(&shell));
        assert_eq!((std::fs::read(&shell).unwrap(), std::fs::read(&agent).unwrap()), (b"shell 2".to_vec(), b"agent 1".to_vec()));
        assert_eq!(std::fs::read(&kept).unwrap(), b"something else");
        let mut want = vec!["mandara".to_string(), "mandara-agent".to_string(), name];
        want.sort();
        assert_eq!(names(&bin), want);
    }

    /// An entry that took the place of the kept copy of a destination the
    /// switch never reached stays too, and doesn't stop the shell from
    /// being put back: only the very copies the switch kept are removed.
    #[test]
    fn a_replaced_kept_copy_of_an_unswitched_file_stays() {
        let (_dir, bin, src) = pair_fixture();
        let (shell, agent) = (bin.join("mandara"), bin.join("mandara-agent"));
        stopped_after_the_shell(&src, &shell, &agent);
        let name = names(&bin).into_iter().find(|n| n.starts_with(".mandara-agent.") && n.ends_with(KEPT_SUFFIX)).unwrap();
        let kept = bin.join(&name);
        std::fs::remove_file(&kept).unwrap();
        std::fs::write(&kept, b"something else").unwrap();
        let undo = undo_interrupted(&shell).unwrap();
        assert_eq!(undo, Undo { restored: vec![shell.clone()], not_restored: Vec::new() });
        assert!(!interrupted(&shell));
        assert_eq!((std::fs::read(&shell).unwrap(), std::fs::read(&agent).unwrap()), (b"shell 1".to_vec(), b"agent 1".to_vec()));
        assert_eq!(std::fs::read(&kept).unwrap(), b"something else");
        let mut want = vec!["mandara".to_string(), "mandara-agent".to_string(), name];
        want.sort();
        assert_eq!(names(&bin), want);
    }

    /// Where hard links aren't possible, a destination that is a link is
    /// kept as a link to the same target (dangling or not), never as a
    /// copy of what it leads to; a file is still copied.
    #[test]
    fn a_link_is_kept_as_a_link_without_hard_links() {
        let dir = tempfile::tempdir().unwrap();
        let target = dir.path().join("elsewhere");
        let link = dir.path().join("mandara-agent");
        std::os::unix::fs::symlink(&target, &link).unwrap();
        for dangling in [true, false] {
            if !dangling {
                std::fs::write(&target, b"agent 1").unwrap();
            }
            let kept = keep_with(&link, false).unwrap();
            assert!(kept.symlink_metadata().unwrap().file_type().is_symlink(), "dangling: {dangling}");
            assert_eq!(std::fs::read_link(&kept).unwrap(), target);
        }
        let file = dir.path().join("mandara");
        std::fs::write(&file, b"shell 1").unwrap();
        let kept = keep_with(&file, false).unwrap();
        assert!(kept.symlink_metadata().unwrap().is_file());
        assert_eq!(std::fs::read(&kept).unwrap(), b"shell 1");
    }

    /// `verify` sees each staged copy (exactly what would be renamed into
    /// place) and each destination that stays as it is, before anything
    /// switches; refusing one changes nothing and leaves nothing behind.
    #[test]
    fn verification_runs_on_the_staged_copies_before_any_switch() {
        let (_dir, bin, src) = pair_fixture();
        let (shell, agent) = (bin.join("mandara"), bin.join("mandara-agent"));
        let mut seen = Vec::new();
        let failed = install_verified(&[(&src.join("mandara"), &shell), (&agent, &agent), (&src.join("mandara-agent"), &bin.join("other"))], &|_, _| Ok(()), &mut |src, dst, file| {
            seen.push((src.to_path_buf(), dst.to_path_buf(), std::fs::read(file).unwrap()));
            // Nothing has switched yet.
            assert_eq!(std::fs::read(&shell).unwrap(), b"shell 1");
            if dst.ends_with("other") { Err(std::io::Error::other("not this version")) } else { Ok(()) }
        })
        .unwrap_err();
        assert_eq!(failed.path, bin.join("other"));
        assert_eq!(seen, [(src.join("mandara"), shell.clone(), b"shell 2".to_vec()), (agent.clone(), agent.clone(), b"agent 1".to_vec()), (src.join("mandara-agent"), bin.join("other"), b"agent 2".to_vec())]);
        assert_eq!(std::fs::read(&shell).unwrap(), b"shell 1");
        assert!(!interrupted(&shell));
        assert_eq!(names(&bin), ["mandara", "mandara-agent"]);
    }

    #[test]
    fn dropins_are_emptied_in_their_own_syntax() {
        assert!(emptied_dropin("niri.kdl").starts_with("// "));
        assert!(emptied_dropin("hyprland.lua").starts_with("-- "));
        assert!(emptied_dropin("mango.conf").starts_with("# "));
        assert!(emptied_dropin("hyprland.conf").contains("mandara setup"));
        // A TOML comment: Umbriel still reads it as an empty file.
        assert!(emptied_dropin("umbriel.toml").starts_with("# "));
    }

    #[test]
    fn finds_the_checkout_of_a_cargo_build() {
        let dir = tempfile::tempdir().unwrap();
        std::fs::write(dir.path().join("Cargo.toml"), "members = [\"crates/mandara-app\"]").unwrap();
        assert!(is_checkout(dir.path()));
        assert_eq!(checkout_of(&dir.path().join("target/release/mandara")).as_deref(), Some(dir.path()));
        assert_eq!(checkout_of(&dir.path().join("target/x86_64-unknown-linux-musl/release/mandara")).as_deref(), Some(dir.path()));
        assert_eq!(checkout_of(Path::new("/home/u/.local/bin/mandara")), None);
    }

    #[test]
    fn an_installed_studio_icon_follows_the_build() {
        let dir = std::env::temp_dir().join(format!("mandara-icon-refresh-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let icon = dir.join(ICON_FILE);
        // Not installed: nothing written.
        assert!(!refresh_installed_icon(&icon).unwrap() && !icon.exists());
        // A customized icon stays.
        std::fs::write(&icon, b"<svg>mine</svg>").unwrap();
        assert!(!refresh_installed_icon(&icon).unwrap());
        assert_eq!(std::fs::read(&icon).unwrap(), b"<svg>mine</svg>");
        // The icon an earlier release shipped is replaced, a current one left alone.
        let shipped = include_bytes!("../tests/fixtures/studio-icon-shoreline.svg");
        assert!(SHIPPED_ICONS.contains(&mandara_delta::sha256_hex(shipped).as_str()));
        std::fs::write(&icon, shipped).unwrap();
        assert!(refresh_installed_icon(&icon).unwrap());
        assert_eq!(std::fs::read(&icon).unwrap(), ICON_SVG);
        assert!(!refresh_installed_icon(&icon).unwrap());
        std::fs::remove_dir_all(&dir).unwrap();
    }
}
