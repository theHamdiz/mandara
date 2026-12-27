//! First-party **companions**: optional executables Mandara ships beside the
//! shell for features whose dependencies would otherwise sit in every
//! install (the on-device AI agent's inference runtime is the first one).
//!
//! A companion is built from this workspace with the shell, released with the
//! shell (one archive per target and small patches from the last releases'
//! builds, signed in the same `SHA256SUMS`) and always runs the **same
//! version** as the shell that starts it. It lives next to the
//! shell executable (`~/.local/bin`, `/usr/bin`, a Nix store path or cargo's
//! `target/<profile>/`), so finding it needs no configuration.
//!
//! That folder is the only place a companion is ever looked for, on
//! purpose: it belongs to exactly one installation (the `mandara` in it),
//! every process (the shell, Studio, the CLI, the installer) derives it from
//! the shell's own path rather than from its environment, and whoever can
//! write it can already replace the shell itself, so a companion adds no
//! new place an executable can be swapped from.
//!
//! Every party (the shell, the installer, the updater, the release tooling and
//! the companions themselves) reads this one table, so a new companion is one
//! entry here plus its crate.
//!
//! # Changing a shell and its companions
//!
//! Every party that changes a shell's executable or a companion slot (the
//! installer's install and `mandara uninstall`, the updater, a companion
//! install or removal, and a rollback) follows four rules:
//!
//! 1. **One lock.** It holds [`lock_shell`] (the shell's folder, which holds
//!    its companions too) while it decides and while it writes.
//! 2. **Decide under the lock.** Everything a write depends on is read
//!    again while the lock is held: which companions exist or are wanted,
//!    the shell's identity ([`identity`]) or version, each companion's
//!    identity, and the rollback pairing ([`backup_of`]). A snapshot taken
//!    earlier (for a download or a build) is only compared with it. When
//!    they differ, the party stops, or reports the conflict, instead of
//!    writing over the change.
//! 3. **Check, then report.** Success is reported only after the outcome
//!    was checked with the lock still held: the shell is the one this party
//!    installed, and each companion is the expected file or answers its
//!    handshake for the shell's version.
//! 4. **Recover loudly.** When putting things back fails, every error is
//!    reported (the first one and each failed recovery), and every saved
//!    file is kept and named, never deleted.

use std::io::Read as _;
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

/// The flag every companion answers with one JSON line:
/// `{"id":…,"version":…,"protocol":…}`.
pub const INFO_FLAG: &str = "--companion-info";

/// Suffix of a release archive compressed with zstd (the smaller one).
pub const ZST_SUFFIX: &str = ".tar.zst";
/// Suffix of the same archive compressed with gzip, which releases keep for
/// shells up to 0.66.5 and for systems without zstd.
pub const GZ_SUFFIX: &str = ".tar.gz";

/// One companion executable.
#[derive(Copy, Clone, Debug, PartialEq, Eq)]
pub struct Companion {
    /// Stable id used on the command line and in `update.json`
    /// (`mandara companion install agent`).
    pub id: &'static str,
    /// The executable's file name, next to `mandara`.
    pub binary: &'static str,
    /// The cargo package that builds it.
    pub package: &'static str,
    /// The wire protocol between the shell and this companion. Bumped on any
    /// incompatible change; a companion refuses a shell that speaks another
    /// one, and the shell reports it as needing an update.
    pub protocol: u32,
    /// The English name shown in Studio and the CLI (translate with `tr`).
    pub title: &'static str,
    /// The feature it serves (the configuration table it belongs to).
    pub feature: &'static str,
}

impl Companion {
    /// `mandara-agent-<version>-<target>`: its release archive for the
    /// release target key (`x86_64-linux-gnu`, `…-x86-64-v3`), without the
    /// format's suffix ([`ZST_SUFFIX`], [`GZ_SUFFIX`]).
    pub fn archive_stem(&self, version: &str, target: &str) -> String {
        format!("{}-{}-{target}", self.binary, version.trim_start_matches('v'))
    }

    /// `bin/mandara-agent`: the executable inside its archive.
    pub fn archive_binary(&self) -> String {
        format!("bin/{}", self.binary)
    }

    /// The JSON line [`INFO_FLAG`] prints, for `version`.
    pub fn info_json(&self, version: &str) -> String {
        format!("{{\"id\":{},\"version\":{},\"protocol\":{}}}", json_string(self.id), json_string(version), self.protocol)
    }
}

/// The on-device AI agent: semantic command retrieval and the local command
/// compiler (`mandara-agent worker`), started by the launcher's `!` queries
/// and Studio → AI Shell Agent.
pub const AGENT: Companion = Companion { id: "agent", binary: "mandara-agent", package: "mandara-agent", protocol: 1, title: "AI Shell Agent", feature: "launcher.agent" };

/// The wallpaper generator's engine: renders previews, stills and seamless
/// video loops (`mandara-wallgen serve`), started by the wallpaper generator
/// plugin, the wallpaper picker and Studio → Wallpaper → Generator.
pub const WALLGEN: Companion = Companion { id: "wallgen", binary: "mandara-wallgen", package: "mandara-wallgen", protocol: 1, title: "Wallpaper generator", feature: "wallpaper_generator" };

/// Boot look: detects the bootloader and splash, prepares themes, plans and
/// (as a root-owned copy, through pkexec) applies and restores them
/// (`mandara-boot-look serve` / `admin`), started by the Boot look plugin and
/// Studio → Themes → Boot.
pub const BOOT_LOOK: Companion = Companion { id: "boot-look", binary: "mandara-boot-look", package: "mandara-boot-look", protocol: 1, title: "Boot look", feature: "plugins.boot-look" };

/// Every companion, in display order.
pub const ALL: &[&Companion] = &[&AGENT, &WALLGEN, &BOOT_LOOK];

/// A companion by its id.
pub fn find(id: &str) -> Option<&'static Companion> {
    ALL.iter().copied().find(|c| c.id == id)
}

/// The folder companions of the shell at `shell_exe` live in: the shell's
/// own (see the module's notes). `None` when that isn't absolute: a bare
/// `mandara` (its path unknown) must not make a companion resolve against
/// the caller's working folder.
pub fn dir_for(shell_exe: &Path) -> Option<PathBuf> {
    shell_exe.parent().filter(|p| p.is_absolute()).map(Path::to_path_buf)
}

/// Where `companion` belongs for the shell at `shell_exe` (`None`: see
/// [`dir_for`]).
pub fn path_for(companion: &Companion, shell_exe: &Path) -> Option<PathBuf> {
    dir_for(shell_exe).map(|dir| dir.join(companion.binary))
}

/// What a companion answered to [`INFO_FLAG`], judged for one companion
/// and one shell version. The shell's probe and the installer both read
/// answers with [`handshake`], so they accept exactly the same ones.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Handshake {
    /// The expected companion, speaking its protocol. `current`: the same
    /// version as the shell.
    Ready { version: String, current: bool },
    /// The expected companion, speaking another protocol.
    Incompatible { version: String, protocol: u32 },
    /// Another companion (`id`) answered.
    Foreign { id: String },
    /// Not a handshake at all: why.
    Invalid(Malformed),
}

/// Why an answer isn't a handshake. Readers word it in the user's language
/// (this crate has no catalog: the catalog crate depends on it).
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Malformed {
    /// Not one JSON value; the parser's (technical) reason.
    NotJson(String),
    /// JSON, but not one object with a string `id` and `version` and a
    /// numeric `protocol`; what it was, shortened.
    Fields(String),
}

/// Reads `answer` (what `companion` printed for [`INFO_FLAG`]) for the
/// shell of `shell_version`.
pub fn handshake(companion: &Companion, answer: &[u8], shell_version: &str) -> Handshake {
    let value: serde_json::Value = match serde_json::from_slice(answer.trim_ascii()) {
        Ok(value) => value,
        Err(e) => return Handshake::Invalid(Malformed::NotJson(e.to_string())),
    };
    let field = |name: &str| value.get(name);
    let (Some(id), Some(version), Some(protocol)) = (
        field("id").and_then(serde_json::Value::as_str),
        field("version").and_then(serde_json::Value::as_str),
        field("protocol").and_then(serde_json::Value::as_u64).and_then(|p| u32::try_from(p).ok()),
    ) else {
        return Handshake::Invalid(Malformed::Fields(truncated(&value.to_string())));
    };
    if id != companion.id {
        return Handshake::Foreign { id: id.to_string() };
    }
    if protocol != companion.protocol {
        return Handshake::Incompatible { version: version.to_string(), protocol };
    }
    Handshake::Ready { current: version.trim_start_matches('v') == shell_version.trim_start_matches('v'), version: version.to_string() }
}

/// Longest an unexpected answer is quoted.
const QUOTED_CHARS: usize = 80;

fn truncated(s: &str) -> String {
    match s.char_indices().nth(QUOTED_CHARS) {
        Some((at, _)) => format!("{}…", &s[..at]),
        None => s.to_string(),
    }
}

/// How long [`lock_folder`] waits for another party by default: longer
/// than any one write of a shell or companion takes.
pub const LOCK_TIMEOUT: Duration = Duration::from_secs(30);
const LOCK_POLL: Duration = Duration::from_millis(50);

/// An exclusive advisory lock on one folder. Released when dropped.
#[derive(Debug)]
pub struct FolderLock {
    _dir: std::fs::File,
}

/// Why a folder couldn't be locked. Readers word it in the user's language
/// (see [`Malformed`]).
#[derive(Debug)]
pub enum LockError {
    /// Another party held it for the whole timeout.
    Busy(PathBuf),
    /// It couldn't be opened or locked.
    Failed(PathBuf, std::io::Error),
}

impl LockError {
    /// The folder concerned.
    pub fn dir(&self) -> &Path {
        match self {
            LockError::Busy(dir) | LockError::Failed(dir, _) => dir,
        }
    }
}

/// Locks `dir` (`flock` on the folder itself, so no lock file is left
/// behind), waiting at most `timeout` for whoever holds it. Never nest two
/// locks on one folder in one process: they would wait for each other.
pub fn lock_folder(dir: &Path, timeout: Duration) -> Result<FolderLock, LockError> {
    let file = std::fs::File::open(dir).map_err(|e| LockError::Failed(dir.to_path_buf(), e))?;
    let start = Instant::now();
    loop {
        match file.try_lock() {
            Ok(()) => return Ok(FolderLock { _dir: file }),
            Err(std::fs::TryLockError::WouldBlock) if start.elapsed() < timeout => std::thread::sleep(LOCK_POLL),
            Err(std::fs::TryLockError::WouldBlock) => return Err(LockError::Busy(dir.to_path_buf())),
            Err(std::fs::TryLockError::Error(e)) => return Err(LockError::Failed(dir.to_path_buf(), e)),
        }
    }
}

/// The lock held while a shell or one of its companions is replaced (by
/// the updater, a companion install or removal, a rollback, the installer
/// or `mandara uninstall`), so a slower party can't write an older release
/// over what a faster one just installed. Released when dropped. See the
/// module's rules.
#[derive(Debug)]
pub struct ShellLock {
    _held: FolderLock,
}

/// Locks the shell at `shell_exe` and its companions: the shell's own
/// folder ([`lock_folder`]), which every party takes, waiting at most
/// `timeout`. A shell whose folder isn't absolute (its path unknown) can't
/// be locked.
pub fn lock_shell(shell_exe: &Path, timeout: Duration) -> Result<ShellLock, LockError> {
    let shell_dir = shell_exe.parent().filter(|p| p.is_absolute()).ok_or_else(|| LockError::Failed(shell_exe.to_path_buf(), std::io::ErrorKind::InvalidInput.into()))?;
    lock_folder(shell_dir, timeout).map(|held| ShellLock { _held: held })
}

/// Suffix of the previous copy kept for `mandara update rollback`
/// (`mandara.old`, `mandara-agent.old`).
const BACKUP_SUFFIX: &str = ".old";
/// Suffix (after `.<binary>.old`) of the record pairing a companion's
/// rollback copy with the shell's.
const PAIR_SUFFIX: &str = ".pair";
/// Largest pairing record read: a path of `PATH_MAX` bytes, hex-encoded,
/// and its identity.
const MAX_PAIR_BYTES: u64 = 2 * 4096 + 128;

/// The previous copy of `file` kept for rollback (`<file>.old`).
pub fn backup_path(file: &Path) -> PathBuf {
    let mut name = file.file_name().unwrap_or_default().to_os_string();
    name.push(BACKUP_SUFFIX);
    file.with_file_name(name)
}

/// A file's identity: device, inode, size and modification time (all
/// change when the file is replaced). `None` when it isn't a file.
pub fn identity(path: &Path) -> Option<String> {
    std::fs::metadata(path).ok().as_ref().and_then(identity_of)
}

/// [`identity`] of a file already open (its `metadata`): what is read
/// from that file is the file with this identity, whatever its path holds
/// by then.
pub fn identity_of(m: &std::fs::Metadata) -> Option<String> {
    use std::os::unix::fs::MetadataExt as _;
    m.is_file().then(|| format!("{} {} {} {} {}", m.dev(), m.ino(), m.size(), m.mtime(), m.mtime_nsec()))
}

/// `.<binary>.old.pair`: which shell rollback copy a companion's
/// `<binary>.old` belongs to.
pub fn pair_path(companion_path: &Path) -> PathBuf {
    let backup = backup_path(companion_path);
    backup.with_file_name(format!(".{}{PAIR_SUFFIX}", backup.file_name().unwrap_or_default().to_string_lossy()))
}

/// Whom a companion's rollback copy belongs to.
///
/// A companion's `<binary>.old` is only restored with the shell's
/// `mandara.old` it was kept with: a hidden `.<binary>.old.pair` beside it
/// names that shell copy and its [`identity`], which changes whenever the
/// shell's copy is replaced. A copy without a matching record is never
/// restored with the shell.
#[derive(Copy, Clone, Debug, PartialEq, Eq)]
pub enum Backup {
    /// There is none.
    None,
    /// The shell rollback copy given (`mandara.old`): they go back together.
    Ours,
    /// Not this shell copy's: no record, a record naming another file, or
    /// the shell copy it names was replaced since.
    Stale,
}

/// Whom `companion_path`'s rollback copy belongs to, for the shell whose
/// rollback copy is `shell_backup`.
pub fn backup_of(companion_path: &Path, shell_backup: &Path) -> Backup {
    if !backup_path(companion_path).is_file() {
        return Backup::None;
    }
    let mut text = String::new();
    let read = std::fs::File::open(pair_path(companion_path)).and_then(|f| f.take(MAX_PAIR_BYTES).read_to_string(&mut text));
    let Some((path, id)) = read.ok().and(text.split_once('\n')).and_then(|(path, id)| Some((decode_path(path)?, id.trim_end()))) else { return Backup::Stale };
    if path == shell_backup && identity(&path).as_deref() == Some(id) { Backup::Ours } else { Backup::Stale }
}

/// Records that `companion_path`'s rollback copy goes with `shell_backup`:
/// its path (hex-encoded, so every path round-trips, newlines and all) and
/// its identity, one per line.
pub fn pair(companion_path: &Path, shell_backup: &Path) -> std::io::Result<()> {
    let id = identity(shell_backup).ok_or_else(|| std::io::Error::new(std::io::ErrorKind::NotFound, shell_backup.display().to_string()))?;
    std::fs::write(pair_path(companion_path), format!("{}\n{id}\n", encode_path(shell_backup)))
}

/// Drops `companion_path`'s rollback copy and its record (a missing one is
/// fine).
pub fn drop_backup(companion_path: &Path) -> std::io::Result<()> {
    for file in [pair_path(companion_path), backup_path(companion_path)] {
        if let Err(e) = std::fs::remove_file(&file)
            && e.kind() != std::io::ErrorKind::NotFound
        {
            return Err(std::io::Error::new(e.kind(), format!("{}: {e}", file.display())));
        }
    }
    Ok(())
}

/// Removes the companion at `path` (a missing one is fine), with its
/// rollback copy and that copy's record. Call with the shell locked
/// ([`lock_shell`]).
///
/// The rollback copy goes first: a removal stopped halfway leaves the
/// companion installed with nothing for a rollback to put back, never a
/// companion that looks removed but that a rollback would bring back.
/// Running the removal again finishes it.
pub fn remove_companion(path: &Path) -> std::io::Result<()> {
    drop_backup(path)?;
    if let Err(e) = std::fs::remove_file(path)
        && e.kind() != std::io::ErrorKind::NotFound
    {
        return Err(std::io::Error::new(e.kind(), format!("{}: {e}", path.display())));
    }
    Ok(())
}

/// The subcommand of the shell that installs, lists and removes
/// companions (`mandara companion …`).
pub const COMPANION_SUBCOMMAND: &str = "companion";

/// `s` as one POSIX shell word, so a path with spaces (or quotes) pasted
/// into a terminal stays one argument: single-quoted when it needs any
/// quoting. One that isn't UTF-8 is written byte for byte as `$'…'`, each
/// byte that isn't printable ASCII as `\xNN`, so it still names the very
/// file (a lossy conversion would name another).
pub fn shell_word(s: impl AsRef<std::ffi::OsStr>) -> String {
    use std::fmt::Write as _;
    use std::os::unix::ffi::OsStrExt as _;
    let bytes = s.as_ref().as_bytes();
    match std::str::from_utf8(bytes) {
        Ok(s) if !s.is_empty() && s.chars().all(|c| c.is_ascii_alphanumeric() || "/._-+=:,@%".contains(c)) => s.to_string(),
        Ok(s) => format!("'{}'", s.replace('\'', "'\\''")),
        Err(_) => {
            let mut word = String::from("$'");
            for &b in bytes {
                match b {
                    b'\\' | b'\'' => {
                        word.push('\\');
                        word.push(char::from(b));
                    }
                    0x20..=0x7e => word.push(char::from(b)),
                    _ => {
                        let _ = write!(word, "\\x{b:02x}");
                    }
                }
            }
            word.push('\'');
            word
        }
    }
}

/// The command that installs the companion `id` beside the shell at
/// `shell_exe`: that very executable, as one shell word. A bare `mandara`
/// would reach whichever Mandara comes first on `PATH`, and companions are
/// installed beside the shell that runs the command.
pub fn install_command(shell_exe: &Path, id: &str) -> String {
    format!("{} {COMPANION_SUBCOMMAND} install {id}", shell_word(shell_exe))
}

/// A path's bytes as lowercase hex, so every path (newlines and all) fits
/// on one line of a record ([`decode_path`] reads it back).
pub fn encode_path(path: &Path) -> String {
    use std::fmt::Write as _;
    use std::os::unix::ffi::OsStrExt as _;
    let bytes = path.as_os_str().as_bytes();
    let mut out = String::with_capacity(bytes.len() * 2);
    for b in bytes {
        let _ = write!(out, "{b:02x}");
    }
    out
}

/// [`encode_path`] reversed; `None` for anything else.
pub fn decode_path(hex: &str) -> Option<PathBuf> {
    use std::os::unix::ffi::OsStringExt as _;
    if hex.is_empty() || !hex.len().is_multiple_of(2) {
        return None;
    }
    let bytes = (0..hex.len()).step_by(2).map(|i| hex.get(i..i + 2).and_then(|b| u8::from_str_radix(b, 16).ok())).collect::<Option<Vec<u8>>>()?;
    Some(PathBuf::from(std::ffi::OsString::from_vec(bytes)))
}

/// A JSON string literal (the info line carries only ids and versions, but
/// a hand-built version string must still not break the line).
fn json_string(s: &str) -> String {
    let mut out = String::with_capacity(s.len() + 2);
    out.push('"');
    for c in s.chars() {
        match c {
            '"' => out.push_str("\\\""),
            '\\' => out.push_str("\\\\"),
            c if u32::from(c) < 0x20 => out.push_str(&format!("\\u{:04x}", u32::from(c))),
            c => out.push(c),
        }
    }
    out.push('"');
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The repair command names the very shell it is for, quoted only
    /// when it has to be, so pasting it never reaches another install.
    #[test]
    fn install_commands_name_the_shell_as_one_word() {
        assert_eq!(install_command(Path::new("/opt/demo/bin/mandara"), "agent"), "/opt/demo/bin/mandara companion install agent");
        assert_eq!(install_command(Path::new("/home/a b/bin/mandara"), "agent"), "'/home/a b/bin/mandara' companion install agent");
        assert_eq!(install_command(Path::new("/it's/mandara"), "agent"), "'/it'\\''s/mandara' companion install agent");
        assert_eq!(shell_word(""), "''");
        // Not UTF-8: every byte kept, escaped where it isn't printable.
        use std::os::unix::ffi::OsStrExt as _;
        let odd = std::ffi::OsStr::from_bytes(b"/opt/caf\xe9 it's\\/mandara");
        assert_eq!(install_command(Path::new(odd), "agent"), r"$'/opt/caf\xe9 it\'s\\/mandara' companion install agent");
    }

    #[test]
    fn companions_are_unique_and_named_after_the_shell() {
        for (i, c) in ALL.iter().enumerate() {
            assert!(c.binary.starts_with("mandara-"), "{}", c.binary);
            assert!(c.protocol > 0);
            assert!(!c.id.is_empty() && c.id.bytes().all(|b| b.is_ascii_lowercase() || b == b'-'));
            assert!(ALL[i + 1..].iter().all(|o| o.id != c.id && o.binary != c.binary));
            assert_eq!(find(c.id), Some(*c));
        }
        assert_eq!(find("nope"), None);
    }

    #[test]
    fn companions_live_next_to_the_shell() {
        for exe in ["/home/u/.local/bin/mandara", "/usr/bin/mandara", "/nix/store/abc-mandara-0.54.0/bin/mandara", "/src/m/target/release/mandara"] {
            let exe = Path::new(exe);
            assert_eq!(dir_for(exe).as_deref(), exe.parent());
            assert_eq!(path_for(&AGENT, exe), exe.parent().map(|d| d.join(AGENT.binary)));
        }
        // A shell whose path is unknown (`self_exe`'s bare `mandara`) or
        // relative has no companions, rather than ones resolved against the
        // caller's working folder.
        for exe in ["mandara", "./mandara", "bin/mandara", ""] {
            assert_eq!(dir_for(Path::new(exe)), None, "{exe:?}");
        }
    }

    /// The variable an earlier build of this branch read to move companions.
    const RETIRED_DIR_ENV: &str = "MANDARA_COMPANION_DIR";

    /// Runs only as the child of
    /// [`the_companion_folder_never_comes_from_the_environment`].
    #[test]
    #[ignore = "subprocess fixture for the_companion_folder_never_comes_from_the_environment"]
    fn companion_folder_child() {
        assert!(std::env::var_os(RETIRED_DIR_ENV).is_some(), "started by the parent test");
        assert_eq!(dir_for(Path::new("/usr/bin/mandara")), Some(PathBuf::from("/usr/bin")));
        assert_eq!(dir_for(Path::new("mandara")), None);
    }

    /// Every process finds a shell's companions from the shell's own path,
    /// whatever its environment says: a shell, Studio and a terminal always
    /// agree on one folder, which belongs to that installation alone and
    /// which only those who can replace the shell can write.
    #[test]
    fn the_companion_folder_never_comes_from_the_environment() {
        let out = std::process::Command::new(std::env::current_exe().unwrap())
            .args(["--exact", "companions::tests::companion_folder_child", "--ignored", "--test-threads=1"])
            .env(RETIRED_DIR_ENV, "/tmp/elsewhere")
            .output()
            .unwrap();
        assert!(out.status.success(), "{}{}", String::from_utf8_lossy(&out.stdout), String::from_utf8_lossy(&out.stderr));
        assert!(String::from_utf8_lossy(&out.stdout).contains("1 passed"), "the child ran");
    }

    #[test]
    fn archive_and_info_names() {
        assert_eq!(AGENT.archive_stem("v0.54.0", "x86_64-linux-gnu-x86-64-v3"), "mandara-agent-0.54.0-x86_64-linux-gnu-x86-64-v3");
        assert_eq!(AGENT.archive_binary(), "bin/mandara-agent");
        assert_eq!(AGENT.info_json("0.54.0"), r#"{"id":"agent","version":"0.54.0","protocol":1}"#);
        assert_eq!(WALLGEN.archive_stem("0.54.0", "aarch64-linux-gnu"), "mandara-wallgen-0.54.0-aarch64-linux-gnu");
        assert_eq!(BOOT_LOOK.archive_binary(), "bin/mandara-boot-look");
        assert_eq!(find("boot-look"), Some(&BOOT_LOOK));
        assert_eq!(json_string("a\"b\\\n"), r#""a\"b\\\u000a""#);
    }

    #[test]
    fn handshakes_are_judged_by_id_protocol_and_version() {
        let ready = AGENT.info_json("0.54.0");
        assert_eq!(handshake(&AGENT, format!("{ready}\n").as_bytes(), "0.54.0"), Handshake::Ready { version: "0.54.0".into(), current: true });
        assert_eq!(handshake(&AGENT, ready.as_bytes(), "v0.54.0"), Handshake::Ready { version: "0.54.0".into(), current: true });
        assert_eq!(handshake(&AGENT, ready.as_bytes(), "0.55.0"), Handshake::Ready { version: "0.54.0".into(), current: false });
        let newer = Companion { protocol: AGENT.protocol + 1, ..AGENT };
        assert_eq!(handshake(&AGENT, newer.info_json("9.9.9").as_bytes(), "0.54.0"), Handshake::Incompatible { version: "9.9.9".into(), protocol: AGENT.protocol + 1 });
        let other = Companion { id: "other", ..AGENT };
        assert_eq!(handshake(&AGENT, other.info_json("0.54.0").as_bytes(), "0.54.0"), Handshake::Foreign { id: "other".into() });
        assert!(matches!(handshake(&AGENT, b"hello", "1"), Handshake::Invalid(Malformed::NotJson(_))));
        assert_eq!(handshake(&AGENT, b"{}", "1"), Handshake::Invalid(Malformed::Fields("{}".into())));
        for bad in ["", "hello", "[]", r#"{"id":"agent","version":"1"}"#, r#"{"id":"agent","version":1,"protocol":1}"#, r#"{"id":"agent","version":"1","protocol":-1}"#, r#"{"id":"agent","version":"1","protocol":4294967296}"#] {
            assert!(matches!(handshake(&AGENT, bad.as_bytes(), "1"), Handshake::Invalid(_)), "{bad:?}");
        }
        let Handshake::Invalid(Malformed::Fields(why)) = handshake(&AGENT, format!("{{\"x\":\"{}\"}}", "y".repeat(500)).as_bytes(), "1") else { panic!() };
        assert!(why.chars().count() < 200, "{why}");
    }

    #[test]
    fn a_folder_lock_excludes_other_holders_until_dropped() {
        let dir = std::env::temp_dir().join(format!("mandara-version-lock-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let held = lock_folder(&dir, LOCK_TIMEOUT).unwrap();
        let started = Instant::now();
        let busy = lock_folder(&dir, Duration::from_millis(150)).unwrap_err();
        assert!(matches!(&busy, LockError::Busy(d) if d == &dir), "{busy:?}");
        assert!(started.elapsed() >= Duration::from_millis(150));
        drop(held);
        drop(lock_folder(&dir, Duration::ZERO).unwrap());
        assert!(std::fs::read_dir(&dir).unwrap().next().is_none(), "no lock file is left behind");
        std::fs::remove_dir(&dir).unwrap();
        assert!(matches!(lock_folder(&dir, Duration::ZERO), Err(LockError::Failed(..))), "a missing folder can't be locked");
    }

    /// Every party locks the shell's own folder: two parties changing one
    /// shell (or its companions, which live there) take turns, while another
    /// installation's writer doesn't wait for them.
    #[test]
    fn shell_locks_exclude_other_writers_of_the_same_shell() {
        let root = std::env::temp_dir().join(format!("mandara-version-shell-lock-{}", std::process::id()));
        let (a, b) = (root.join("a"), root.join("b"));
        for d in [&a, &b] {
            std::fs::create_dir_all(d).unwrap();
        }
        let (shell_a, shell_b) = (a.join("mandara"), b.join("mandara"));
        let busy = |exe: &Path| matches!(lock_shell(exe, Duration::from_millis(60)), Err(LockError::Busy(_)));
        let held = lock_shell(&shell_a, LOCK_TIMEOUT).unwrap();
        assert!(busy(&shell_a));
        assert!(busy(&a.join(AGENT.binary)), "a companion's writer takes the same lock");
        assert!(!busy(&shell_b), "another installation's writer doesn't wait");
        drop(held);
        drop(lock_shell(&shell_a, Duration::ZERO).unwrap());
        assert!(matches!(lock_shell(Path::new("mandara"), Duration::ZERO), Err(LockError::Failed(..))), "a shell whose folder is unknown");
        assert!(matches!(lock_shell(&root.join("gone/mandara"), Duration::ZERO), Err(LockError::Failed(..))), "a shell folder that doesn't exist");
        std::fs::remove_dir_all(&root).unwrap();
    }

    #[test]
    fn pairing_records_round_trip_any_path() {
        let root = std::env::temp_dir().join(format!("mandara-version-pair-{}", std::process::id()));
        // A run stopped halfway may have left its files under this name.
        let _ = std::fs::remove_dir_all(&root);
        let bin = root.join("odd\nprefix/bin");
        std::fs::create_dir_all(&bin).unwrap();
        let (shell, agent) = (bin.join("mandara"), bin.join(AGENT.binary));
        let shell_backup = backup_path(&shell);
        assert_eq!(shell_backup, bin.join("mandara.old"));
        assert_eq!(pair_path(&agent), bin.join(".mandara-agent.old.pair"));
        assert_eq!(decode_path(&encode_path(&shell_backup)), Some(shell_backup.clone()));
        for bad in ["", "0", "zz", "6\n"] {
            assert_eq!(decode_path(bad), None, "{bad:?}");
        }
        assert_eq!(backup_of(&agent, &shell_backup), Backup::None);
        std::fs::write(&shell_backup, b"shell 1").unwrap();
        std::fs::write(backup_path(&agent), b"agent 1").unwrap();
        assert_eq!(backup_of(&agent, &shell_backup), Backup::Stale, "no record");
        pair(&agent, &shell_backup).unwrap();
        assert_eq!(backup_of(&agent, &shell_backup), Backup::Ours);
        assert_eq!(backup_of(&agent, &root.join("elsewhere/mandara.old")), Backup::Stale, "another shell copy's");
        // The shell copy it names was replaced: nobody's any more.
        std::fs::write(&shell_backup, b"shell 1, rebuilt").unwrap();
        assert_eq!(backup_of(&agent, &shell_backup), Backup::Stale);
        std::fs::remove_dir_all(&root).unwrap();
    }

    /// Removing a companion takes its rollback copy and record along.
    #[test]
    fn removing_a_companion_takes_its_rollback_copy_along() {
        let root = std::env::temp_dir().join(format!("mandara-version-remove-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        std::fs::create_dir_all(&root).unwrap();
        let agent = root.join(AGENT.binary);
        let shell_backup = backup_path(&root.join("mandara"));
        std::fs::write(&shell_backup, b"shell").unwrap();
        std::fs::write(&agent, b"agent 2").unwrap();
        std::fs::write(backup_path(&agent), b"agent 1").unwrap();
        pair(&agent, &shell_backup).unwrap();
        remove_companion(&agent).unwrap();
        assert!(!agent.exists() && !backup_path(&agent).exists() && !pair_path(&agent).exists());
        // Missing already: fine.
        remove_companion(&agent).unwrap();
        // Stopped before the companion itself went (here it can't: a
        // folder took its place): its rollback copy and record are gone
        // already, so a rollback can't bring back what is being removed.
        std::fs::write(backup_path(&agent), b"agent 1").unwrap();
        pair(&agent, &shell_backup).unwrap();
        std::fs::create_dir(&agent).unwrap();
        std::fs::write(agent.join("x"), b"").unwrap();
        assert!(remove_companion(&agent).is_err());
        assert!(!backup_path(&agent).exists() && !pair_path(&agent).exists());
        assert_eq!(backup_of(&agent, &shell_backup), Backup::None);
        std::fs::remove_dir_all(&root).unwrap();
    }

    /// An open file's identity is the identity of its path while that
    /// path still names it, and stays its own once the path is replaced.
    #[test]
    fn an_open_file_keeps_its_identity_when_its_path_is_replaced() {
        let dir = std::env::temp_dir().join(format!("mandara-version-identity-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let (file, other) = (dir.join("mandara"), dir.join("other"));
        std::fs::write(&file, b"one").unwrap();
        let open = std::fs::File::open(&file).unwrap();
        let before = identity_of(&open.metadata().unwrap());
        assert_eq!(before, identity(&file));
        std::fs::write(&other, b"two").unwrap();
        std::fs::rename(&other, &file).unwrap();
        assert_eq!(identity_of(&open.metadata().unwrap()), before);
        assert_ne!(identity(&file), before);
        assert_eq!(identity_of(&std::fs::metadata(&dir).unwrap()), None, "folders have none");
        std::fs::remove_dir_all(&dir).unwrap();
    }
}
