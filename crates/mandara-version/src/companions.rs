//! First-party **companions**: optional executables Mandara ships beside the
//! shell for features whose dependencies would otherwise sit in every
//! install (the on-device AI agent's inference runtime is the first one).
//!
//! A companion is built from this workspace with the shell, released with the
//! shell (one archive per target, signed in the same `SHA256SUMS`) and always
//! runs the **same version** as the shell that starts it. It lives next to the
//! shell executable (`~/.local/bin`, `/usr/bin`, a Nix store path or cargo's
//! `target/<profile>/`), so finding it needs no configuration;
//! [`DIR_ENV`] overrides the folder for tests.
//!
//! Every party (the shell, the installer, the updater, the release tooling and
//! the companions themselves) reads this one table, so a new companion is one
//! entry here plus its crate.

use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

/// Overrides the folder companions are looked for in (tests, sandboxes).
pub const DIR_ENV: &str = "MANDARA_COMPANION_DIR";
/// The flag every companion answers with one JSON line:
/// `{"id":…,"version":…,"protocol":…}`.
pub const INFO_FLAG: &str = "--companion-info";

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
    /// `mandara-agent-<version>-<target>.tar.gz`: its release archive for
    /// the release target key (`x86_64-linux-gnu`, `…-x86-64-v3`).
    pub fn archive_name(&self, version: &str, target: &str) -> String {
        format!("{}-{}-{target}.tar.gz", self.binary, version.trim_start_matches('v'))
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

/// Every companion, in display order.
pub const ALL: &[&Companion] = &[&AGENT];

/// A companion by its id.
pub fn find(id: &str) -> Option<&'static Companion> {
    ALL.iter().copied().find(|c| c.id == id)
}

/// The folder companions of the shell at `shell_exe` live in: [`DIR_ENV`]
/// when set to an absolute path, else the shell's own folder. `None` when
/// neither is absolute: a bare `mandara` (its path unknown) must not make a
/// companion resolve against the caller's working folder.
pub fn dir_for(shell_exe: &Path) -> Option<PathBuf> {
    dir_with(shell_exe, std::env::var_os(DIR_ENV).map(PathBuf::from).as_deref())
}

/// [`dir_for`] with the [`DIR_ENV`] value given (`overridden`), for a
/// party that read the environment once (the installer).
pub fn dir_with(shell_exe: &Path, overridden: Option<&Path>) -> Option<PathBuf> {
    match overridden.filter(|d| d.is_absolute()) {
        Some(dir) => Some(dir.to_path_buf()),
        None => shell_exe.parent().filter(|p| p.is_absolute()).map(Path::to_path_buf),
    }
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

/// The locks held while a shell or one of its companions is replaced (by
/// the updater, a companion install or removal, a rollback, the installer
/// or `mandara uninstall`), so a slower party can't write an older release
/// over what a faster one just installed. Released when dropped.
#[derive(Debug)]
pub struct ShellLock {
    _held: Vec<FolderLock>,
}

/// Locks the shell at `shell_exe` and its companion folder `companions`
/// ([`dir_with`]):
///
/// - the shell's own folder, always: one lock per shell that every party
///   takes, whether or not a companion folder exists yet, so a party that
///   finds no override folder and one that has just created it still take
///   turns;
/// - the companion folder too when it is another, existing folder, so
///   shells sharing it take turns on its companions.
///
/// Both are taken in one order for every party (by device and inode), so
/// two parties never wait for each other. Create the companion folder
/// first when it will be written.
pub fn lock_shell(shell_exe: &Path, companions: Option<&Path>, timeout: Duration) -> Result<ShellLock, LockError> {
    use std::os::unix::fs::MetadataExt as _;
    let shell_dir = shell_exe.parent().filter(|p| p.is_absolute()).ok_or_else(|| LockError::Failed(shell_exe.to_path_buf(), std::io::ErrorKind::InvalidInput.into()))?;
    let key = |dir: &Path| std::fs::metadata(dir).map(|m| (m.dev(), m.ino())).map_err(|e| LockError::Failed(dir.to_path_buf(), e));
    let mut dirs = vec![(key(shell_dir)?, shell_dir)];
    if let Some(dir) = companions.filter(|d| d.is_dir()) {
        let id = key(dir)?;
        if id != dirs[0].0 {
            dirs.push((id, dir));
        }
    }
    dirs.sort_by_key(|(id, _)| *id);
    let mut held = Vec::with_capacity(dirs.len());
    for (_, dir) in dirs {
        held.push(lock_folder(dir, timeout)?);
    }
    Ok(ShellLock { _held: held })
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
    fn companions_live_next_to_the_shell_unless_overridden() {
        for exe in ["/home/u/.local/bin/mandara", "/usr/bin/mandara", "/nix/store/abc-mandara-0.54.0/bin/mandara", "/src/m/target/release/mandara"] {
            let exe = Path::new(exe);
            assert_eq!(dir_with(exe, None).as_deref(), exe.parent());
        }
        // A shell whose path is unknown (`self_exe`'s bare `mandara`) or
        // relative has no companions, rather than ones resolved against the
        // caller's working folder.
        for exe in ["mandara", "./mandara", "bin/mandara", ""] {
            assert_eq!(dir_with(Path::new(exe), None), None, "{exe:?}");
            assert_eq!(dir_with(Path::new(exe), Some(Path::new("rel"))), None, "{exe:?}");
        }
        assert_eq!(dir_with(Path::new("mandara"), Some(Path::new("/tmp/c"))), Some(PathBuf::from("/tmp/c")));
        assert_eq!(dir_with(Path::new("/usr/bin/mandara"), Some(Path::new("/tmp/c"))), Some(PathBuf::from("/tmp/c")));
        // A relative override is ignored rather than resolved against the
        // caller's folder.
        assert_eq!(dir_with(Path::new("/usr/bin/mandara"), Some(Path::new("rel"))), Some(PathBuf::from("/usr/bin")));
    }

    #[test]
    fn archive_and_info_names() {
        assert_eq!(AGENT.archive_name("v0.54.0", "x86_64-linux-gnu-x86-64-v3"), "mandara-agent-0.54.0-x86_64-linux-gnu-x86-64-v3.tar.gz");
        assert_eq!(AGENT.archive_binary(), "bin/mandara-agent");
        assert_eq!(AGENT.info_json("0.54.0"), r#"{"id":"agent","version":"0.54.0","protocol":1}"#);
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

    /// Every party locks the shell's own folder, so one that found no
    /// companion folder and one that has just created it still exclude
    /// each other; a companion folder shared by two shells is locked too.
    #[test]
    fn shell_locks_are_stable_and_cover_a_shared_companion_folder() {
        let root = std::env::temp_dir().join(format!("mandara-version-shell-lock-{}", std::process::id()));
        let (a, b, shared) = (root.join("a"), root.join("b"), root.join("shared"));
        for d in [&a, &b] {
            std::fs::create_dir_all(d).unwrap();
        }
        let (shell_a, shell_b) = (a.join("mandara"), b.join("mandara"));
        let busy = |exe: &Path, dir: Option<&Path>| matches!(lock_shell(exe, dir, Duration::from_millis(60)), Err(LockError::Busy(_)));
        // The override folder doesn't exist yet: only the shell's folder is held …
        let early = lock_shell(&shell_a, Some(&shared), LOCK_TIMEOUT).unwrap();
        std::fs::create_dir(&shared).unwrap();
        // … and still excludes a party that finds the folder created.
        assert!(busy(&shell_a, Some(&shared)));
        assert!(busy(&shell_a, None));
        assert!(!busy(&shell_b, Some(&shared)), "another shell's companion folder was free");
        drop(early);
        // Both folders held: the other shell sharing the companion folder waits.
        let both = lock_shell(&shell_a, Some(&shared), LOCK_TIMEOUT).unwrap();
        assert!(busy(&shell_b, Some(&shared)));
        assert!(!busy(&shell_b, None));
        drop(both);
        // The companion folder is the shell's own (by another name): one lock, not two.
        let same = lock_shell(&shell_a, Some(&a.join(".")), Duration::ZERO).unwrap();
        drop(same);
        // Crossed overrides take their locks in one order, so they never deadlock.
        std::thread::scope(|s| {
            for _ in 0..8 {
                s.spawn(|| drop(lock_shell(&shell_a, Some(&b), LOCK_TIMEOUT).unwrap()));
                s.spawn(|| drop(lock_shell(&shell_b, Some(&a), LOCK_TIMEOUT).unwrap()));
            }
        });
        assert!(matches!(lock_shell(Path::new("mandara"), None, Duration::ZERO), Err(LockError::Failed(..))), "a shell whose folder is unknown");
        std::fs::remove_dir_all(&root).unwrap();
    }
}
