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
pub const GENERATED_DROPINS: &[&str] = &["mango.conf", "hyprland.conf", "niri.kdl", "hyprland.lua", "umbriel.toml", "sway.conf", "river.conf", "kwin.conf"];
/// Plasma's XDG autostart entry, distinct from Studio's launcher.
pub const KWIN_AUTOSTART_FILE: &str = "org.mandara.shell.desktop";
/// Ownership contract shared with the KWin setup writer.
pub const KWIN_AUTOSTART_MARKER: &str = "X-Mandara-KWin=true";
/// Mode of the installed binary.
const MODE_EXECUTABLE: u32 = 0o755;
/// The `Exec=` value the packaged desktop entry starts with.
const EXEC_PREFIX: &str = "Exec=mandara";

/// Where an installation lives.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Paths {
    /// `<prefix>/bin`.
    pub bin_dir: PathBuf,
    /// `$XDG_DATA_HOME` (`~/.local/share`).
    pub data_dir: PathBuf,
    /// `$XDG_CONFIG_HOME` (`~/.config`).
    pub config_dir: PathBuf,
}

impl Paths {
    /// From `--prefix` (default `~/.local`) and the XDG variables.
    pub fn new(prefix: Option<&Path>, home: &Path, env: impl Fn(&str) -> Option<String>) -> Paths {
        let xdg = |key: &str, fallback: &str| env(key).filter(|v| v.starts_with('/')).map(PathBuf::from).unwrap_or_else(|| home.join(fallback));
        let prefix = prefix.map(Path::to_path_buf).unwrap_or_else(|| home.join(".local"));
        Paths { bin_dir: prefix.join("bin"), data_dir: xdg("XDG_DATA_HOME", ".local/share"), config_dir: xdg("XDG_CONFIG_HOME", ".config") }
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
}

/// The desktop entry with `Exec=mandara…` pointing at the installed binary
/// (the prefix need not be on `$PATH`).
pub fn desktop_entry(template: &str, binary: &Path) -> String {
    let exec = format!("Exec={}", binary.display());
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
///    staged and kept copy and the staged file's identity, so an install
///    stopped between two renames (killed, or the machine went down) is
///    undone by the next one ([`undo_interrupted`]). Every destination is
///    in that folder.
/// 3. Each is renamed into place. An error puts every replaced file back
///    (and removes one that wasn't there before); the journal stays only
///    when something couldn't be.
/// 4. The journal goes, then the kept copies.
///
/// Installing a file over itself is a no-op. On error, the destination
/// concerned is returned with the error, and with every switched
/// destination that couldn't be put back: its error and the file it
/// replaced, which is then kept rather than removed.
pub fn install_binaries(pairs: &[(&Path, &Path)]) -> Result<(), InstallError> {
    finish(prepare(pairs)?, &mut |_| {})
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
pub(crate) fn prepare<'a>(pairs: &[(&Path, &'a Path)]) -> Result<Switch<'a>, InstallError> {
    use std::os::unix::fs::PermissionsExt as _;
    let mut entries = Vec::with_capacity(pairs.len());
    for &(src, dst) in pairs {
        if same_file(src, dst) {
            continue;
        }
        let at = |error: std::io::Error| InstallError { path: dst.to_path_buf(), error, unrestored: Vec::new() };
        let mut tmp = tempfile::Builder::new().prefix(&hidden_prefix(dst)).suffix(STAGED_SUFFIX).tempfile_in(parent(dst)).map_err(at)?;
        std::io::copy(&mut std::fs::File::open(src).map_err(at)?, tmp.as_file_mut()).map_err(at)?;
        tmp.as_file().set_permissions(std::fs::Permissions::from_mode(MODE_EXECUTABLE)).map_err(at)?;
        tmp.as_file().sync_all().map_err(at)?;
        let kept = match dst.symlink_metadata() {
            Ok(_) => keep(dst).map(Some),
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(None),
            Err(e) => Err(e),
        }
        .map_err(at)?;
        entries.push((tmp.into_temp_path(), dst, kept));
    }
    // Beside the first destination given, even when that one is already
    // in place: the one place the next install looks.
    let journal = match pairs.first() {
        Some(&(_, first)) if entries.len() > 1 => Some(write_journal(first, &entries).map_err(|error| InstallError { path: journal_path(first), error, unrestored: Vec::new() })?),
        _ => None,
    };
    Ok(Switch { entries, journal })
}

/// Steps 3 and 4 of [`install_binaries`], calling `switched` after each
/// destination is renamed into place (tests make a later step fail there).
pub(crate) fn finish(switch: Switch<'_>, switched: &mut dyn FnMut(&Path)) -> Result<(), InstallError> {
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
                if unrestored.is_empty() {
                    remove_journal(journal.as_deref());
                }
                return Err(InstallError { path: dst.to_path_buf(), error: e.error, unrestored });
            }
        }
    }
    for dir in dirs {
        if let Ok(d) = std::fs::File::open(dir) {
            let _ = d.sync_all();
        }
    }
    // Done: the journal goes before the copies it names, so a journal
    // always finds what it needs to undo the switch. (One that can't be
    // removed only makes the next install undo this one before it installs
    // again.)
    remove_journal(journal.as_deref());
    // The replaced files are dropped (removed) here.
    drop(done);
    Ok(())
}

/// Suffix of the journal of a switch in progress.
const JOURNAL_SUFFIX: &str = "switch";
/// First line of a journal.
const JOURNAL_HEADER: &str = "mandara-switch 1";

/// `.<name>.switch` beside `first`, the first destination of a switch.
fn journal_path(first: &Path) -> PathBuf {
    parent(first).join(format!("{}{JOURNAL_SUFFIX}", hidden_prefix(first)))
}

/// Writes the journal of `entries` beside `first` atomically (synced, then
/// renamed into place, the folder synced). Each line: the destination, its
/// staged file, its kept copy (`-`: none), hex-encoded, then the staged
/// file's identity, which it keeps once renamed into place.
fn write_journal(first: &Path, entries: &[(tempfile::TempPath, &Path, Option<tempfile::TempPath>)]) -> std::io::Result<PathBuf> {
    use std::io::Write as _;
    use mandara_version::companions::{encode_path, identity};
    let mut text = format!("{JOURNAL_HEADER}\n");
    for (staged, dst, kept) in entries {
        let id = identity(staged).ok_or_else(|| std::io::Error::new(std::io::ErrorKind::NotFound, staged.display().to_string()))?;
        let kept = kept.as_deref().map_or_else(|| "-".to_string(), encode_path);
        text.push_str(&format!("{} {} {kept} {id}\n", encode_path(dst), encode_path(staged)));
    }
    let path = journal_path(first);
    let mut tmp = tempfile::Builder::new().prefix(&hidden_prefix(first)).suffix(STAGED_SUFFIX).tempfile_in(parent(first))?;
    tmp.write_all(text.as_bytes())?;
    tmp.as_file().sync_all()?;
    tmp.persist(&path).map_err(|e| e.error)?;
    if let Ok(d) = std::fs::File::open(parent(first)) {
        let _ = d.sync_all();
    }
    Ok(path)
}

fn remove_journal(journal: Option<&Path>) {
    if let Some(journal) = journal {
        let _ = std::fs::remove_file(journal);
        if let Ok(d) = std::fs::File::open(parent(journal)) {
            let _ = d.sync_all();
        }
    }
}

/// One line of a journal.
struct Journaled {
    dst: PathBuf,
    staged: PathBuf,
    kept: Option<PathBuf>,
    id: String,
}

/// The entries of the journal `text` kept in `dir`; `None` when it isn't
/// one, or names a file anywhere else (it only ever names files beside it).
fn read_journal(text: &str, dir: &Path) -> Option<Vec<Journaled>> {
    use mandara_version::companions::decode_path;
    let beside = |hex: &str| decode_path(hex).filter(|p| p.parent() == Some(dir) && p.file_name().is_some());
    let mut lines = text.lines();
    if lines.next()? != JOURNAL_HEADER {
        return None;
    }
    lines
        .map(|line| {
            let mut fields = line.splitn(4, ' ');
            let (dst, staged, kept, id) = (fields.next()?, fields.next()?, fields.next()?, fields.next()?);
            Some(Journaled { dst: beside(dst)?, staged: beside(staged)?, kept: if kept == "-" { None } else { Some(beside(kept)?) }, id: id.to_string() })
        })
        .collect()
}

/// Whether a switch whose first destination is `first` was stopped
/// halfway: its journal is still there.
pub fn interrupted(first: &Path) -> bool {
    journal_path(first).symlink_metadata().is_ok()
}

/// Undoes a switch of several executables ([`install_binaries`]) whose
/// first destination is `first` and which was stopped between its renames,
/// so they are the files they were before it again; returns the
/// destinations put back. Call with the shell's lock held.
///
/// It is undone only while every destination it switched still holds the
/// file it put there (or was already put back by an earlier, interrupted
/// undo): when anything replaced one since (an update, say), that newer
/// state stands and only the leftover staged and kept copies are removed.
/// A journal that can't be read, or names a file outside its folder, is
/// removed. Running it again after it stopped halfway finishes the job.
pub fn undo_interrupted(first: &Path) -> std::io::Result<Vec<PathBuf>> {
    use mandara_version::companions::identity;
    let journal = journal_path(first);
    let text = match std::fs::read_to_string(&journal) {
        Ok(text) => text,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(Vec::new()),
        Err(e) => return Err(std::io::Error::new(e.kind(), format!("{}: {e}", journal.display()))),
    };
    let exists = |p: &Path| p.symlink_metadata().is_ok();
    let gone = |p: &Path| match std::fs::remove_file(p) {
        Err(e) if e.kind() != std::io::ErrorKind::NotFound => Err(std::io::Error::new(e.kind(), format!("{}: {e}", p.display()))),
        _ => Ok(()),
    };
    let entries = read_journal(&text, parent(first)).unwrap_or_default();
    // A switched destination still holds its new file, or an earlier undo
    // already put it back (its kept copy went back in place, or the new
    // file it added was removed).
    let switched = |e: &Journaled| !exists(&e.staged);
    let still_new = |e: &Journaled| identity(&e.dst).as_deref() == Some(e.id.as_str());
    let put_back = |e: &Journaled| !still_new(e) && e.kept.as_deref().map_or(!exists(&e.dst), |k| !exists(k));
    let undo = entries.iter().filter(|e| switched(e)).all(|e| still_new(e) || put_back(e));
    let mut undone = Vec::new();
    for e in entries.iter().rev() {
        if !switched(e) {
            // Never switched: its destination is untouched.
            gone(&e.staged)?;
            if let Some(kept) = &e.kept {
                gone(kept)?;
            }
        } else if undo && still_new(e) {
            match &e.kept {
                Some(kept) => std::fs::rename(kept, &e.dst).map_err(|err| std::io::Error::new(err.kind(), format!("{}: {err}", e.dst.display())))?,
                None => gone(&e.dst)?,
            }
            undone.push(e.dst.clone());
        } else if !undo && let Some(kept) = &e.kept {
            gone(kept)?;
        }
    }
    std::fs::remove_file(&journal).map_err(|e| std::io::Error::new(e.kind(), format!("{}: {e}", journal.display())))?;
    if let Ok(d) = std::fs::File::open(parent(first)) {
        let _ = d.sync_all();
    }
    Ok(undone)
}

/// Suffix of a file being staged next to its final name.
const STAGED_SUFFIX: &str = ".new";
/// Suffix of a replaced file kept until an install completes.
const KEPT_SUFFIX: &str = ".replaced";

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
    let kept = tempfile::Builder::new().prefix(&hidden_prefix(file)).suffix(KEPT_SUFFIX).make_in(parent(file), |path| match std::fs::hard_link(file, path) {
        // Taken: another name is tried.
        Err(e) if e.kind() == std::io::ErrorKind::AlreadyExists => Err(e),
        Err(_) => {
            let mut out = std::fs::OpenOptions::new().write(true).create_new(true).open(path)?;
            let copied = (|| {
                std::io::copy(&mut std::fs::File::open(file)?, &mut out)?;
                out.set_permissions(std::fs::metadata(file)?.permissions())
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

#[cfg(test)]
mod tests {
    use super::*;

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
            assert_eq!(undo_interrupted(&shell).unwrap(), std::slice::from_ref(&shell));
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
        assert_eq!(undo_interrupted(&shell).unwrap(), std::slice::from_ref(&shell));
        assert_eq!((std::fs::read(&shell).unwrap(), std::fs::read(&agent).unwrap()), (b"shell 1".to_vec(), b"agent 1".to_vec()));
        assert_eq!(names(&bin), ["mandara", "mandara-agent"], "no staged, kept or journal file is left");
        assert_eq!(undo_interrupted(&shell).unwrap(), Vec::<PathBuf>::new());
        // A fresh install: the shell it added goes again.
        std::fs::remove_file(&shell).unwrap();
        stop_after_first(false);
        assert_eq!(undo_interrupted(&shell).unwrap(), std::slice::from_ref(&shell));
        assert!(!shell.exists());
        assert_eq!(names(&bin), ["mandara-agent"]);
        // Something replaced the shell since (an update): that stands, and
        // only the leftovers go.
        stop_after_first(true);
        std::fs::write(bin.join("update"), b"shell 3").unwrap();
        std::fs::rename(bin.join("update"), &shell).unwrap();
        assert_eq!(undo_interrupted(&shell).unwrap(), Vec::<PathBuf>::new());
        assert_eq!((std::fs::read(&shell).unwrap(), std::fs::read(&agent).unwrap()), (b"shell 3".to_vec(), b"agent 1".to_vec()));
        assert_eq!(names(&bin), ["mandara", "mandara-agent"]);
        // A completed install leaves no journal; an unreadable one is removed.
        install_binaries(&[(&new_shell, &shell), (&new_agent, &agent)]).unwrap();
        assert!(!interrupted(&shell));
        assert_eq!(names(&bin), ["mandara", "mandara-agent"]);
        std::fs::write(journal_path(&shell), b"something else").unwrap();
        assert_eq!(undo_interrupted(&shell).unwrap(), Vec::<PathBuf>::new());
        assert!(!interrupted(&shell));
        // One naming a file outside its folder is never acted on (read
        // as one, it would remove that file as a new one it added).
        let outside = src.join("mandara");
        let hex = mandara_version::companions::encode_path;
        let id = mandara_version::companions::identity(&outside).unwrap();
        std::fs::write(journal_path(&shell), format!("{JOURNAL_HEADER}\n{} {} - {id}\n", hex(&outside), hex(&bin.join(".gone")))).unwrap();
        assert_eq!(undo_interrupted(&shell).unwrap(), Vec::<PathBuf>::new());
        assert!(!interrupted(&shell) && outside.is_file());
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
        assert_eq!(undo_interrupted(&shell).unwrap(), std::slice::from_ref(&shell));
        assert_eq!((std::fs::read(&shell).unwrap(), std::fs::read(&agent).unwrap()), (b"shell 1".to_vec(), b"agent 1".to_vec()));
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
