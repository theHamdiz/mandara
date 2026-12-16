//! What the root side of Boot look keeps and answers: one record per
//! apply in its backup folder (readable by everyone, so Studio can offer
//! Restore), the theme folders it installed and the outcome it prints.
//! The root side itself is the `mandara-boot-look` companion's `admin`
//! command, run through pkexec from a root-owned copy.

use std::path::PathBuf;

use serde::{Deserialize, Serialize};

use super::plan::{Plan, Step};
use super::{BACKUP_DIR, OPERATIONS_DIR, Sys};

pub const EXIT_OK: i32 = 0;
pub const EXIT_FAILED: i32 = 1;
pub const EXIT_USAGE: i32 = 2;
pub const EXIT_NOT_ROOT: i32 = 3;
pub const EXIT_UNSUPPORTED: i32 = 4;
/// The plan with root's view differs from the approved one.
pub const EXIT_PLAN_CHANGED: i32 = 5;

/// The `(key, previous value)` pairs a GRUB edit replaced.
pub type Previous = Vec<(String, Option<String>)>;

/// A backup id: `YYYYMMDD-HHMMSS-<kind>[-n]`.
pub fn valid_id(id: &str) -> bool {
    !id.is_empty() && id.len() <= 64 && !id.starts_with(['.', '-']) && id.chars().all(|c| c.is_ascii_alphanumeric() || c == '-')
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum State {
    Applied,
    RolledBack,
    Restored,
}

/// How a changed file is undone when it was edited after the apply.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "edit", rename_all = "kebab-case")]
pub enum Edit {
    /// Put the whole copy back.
    Whole,
    GrubKeys { previous: Previous },
    LimineBlock,
    RefindBlock,
    /// Mandara's own file: removed.
    Owned,
    /// Generated (GRUB's menu): rebuilt, not restored.
    Generated,
    /// `plymouthd.conf`: the previous theme is selected again.
    PlymouthConf { previous: Option<String> },
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct FileBackup {
    #[serde(with = "mandara_version::wire_path")]
    pub path: PathBuf,
    pub existed: bool,
    /// The copy's name in the backup folder.
    pub copy: Option<String>,
    /// SHA-256 after the apply (`None`: removed or absent).
    pub after: Option<String>,
    pub edit: Edit,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct DirChange {
    #[serde(with = "mandara_version::wire_path")]
    pub path: PathBuf,
    /// Mandara's previous version of the folder, kept in the backup.
    pub previous: Option<String>,
}

/// One apply, as kept in its backup folder.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Record {
    pub id: String,
    pub created: u64,
    pub kind: String,
    /// What was applied ("mandara-vimix-1080p", "Limine look", …).
    pub what: String,
    pub state: State,
    pub files: Vec<FileBackup>,
    pub dirs: Vec<DirChange>,
    /// The steps to run again after a restore (menu, initramfs, enrol).
    pub regenerate: Vec<Step>,
}

/// The theme folders Mandara installed.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Installed {
    pub dirs: Vec<PathBuf>,
}


/// Every backup record, newest first (readable without root).
pub fn records(sys: &Sys) -> Vec<Record> {
    let mut out: Vec<Record> = std::fs::read_dir(sys.path(BACKUP_DIR)).into_iter().flatten().flatten().filter_map(|e| std::fs::read_to_string(e.path().join("record.json")).ok()).filter_map(|t| serde_json::from_str(&t).ok()).collect();
    out.sort_by(|a: &Record, b: &Record| b.created.cmp(&a.created).then(b.id.cmp(&a.id)));
    out
}

/// The apply "Restore previous" undoes: the newest one still applied.
pub fn latest(sys: &Sys) -> Option<Record> {
    records(sys).into_iter().find(|r| r.state == State::Applied)
}

/// Operation notes kept in [`OPERATIONS_DIR`] (the newest).
pub const OPERATIONS_KEPT: usize = 16;

/// An operation id: the caller's own, from [`new_op`].
pub fn valid_op(op: &str) -> bool {
    op.len() >= 8 && valid_id(op)
}

/// A fresh operation id for an apply or a restore about to be asked for.
pub fn new_op() -> String {
    let nanos = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map(|d| d.as_nanos()).unwrap_or(0);
    format!("{nanos:x}-{:x}", std::process::id())
}

/// What the root side notes about an operation, in
/// `OPERATIONS_DIR/<op>.json`: written (whole, never half) once it holds
/// the lock, and again when it ends.
#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(tag = "state", rename_all = "kebab-case")]
pub enum Note {
    /// The root side `pid` is running it, since this machine started as
    /// `boot` ([`boot_id`]): after a restart the pid may be another
    /// process's.
    Running {
        pid: u32,
        started: u64,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        boot: Option<String>,
    },
    Finished { outcome: Outcome },
}

/// What became of an operation, as far as anyone can tell.
#[derive(Clone, Debug)]
pub enum OpState {
    /// Nothing noted: not approved yet (the approval may still be
    /// waiting), refused before it began, or never asked.
    NotStarted,
    /// Still running with administrator rights.
    Running,
    /// Its root side ended without finishing (it was killed, or the
    /// machine went down): how the machine boots isn't known.
    Interrupted,
    Finished(Outcome),
}

impl OpState {
    /// The name `boot status` shows.
    pub fn name(&self) -> &'static str {
        match self {
            OpState::NotStarted => "not-started",
            OpState::Running => "running",
            OpState::Interrupted => "interrupted",
            OpState::Finished(_) => "finished",
        }
    }
}

/// Where operation `op` is noted (`op` must be [`valid_op`]).
pub fn note_path(sys: &Sys, op: &str) -> PathBuf {
    sys.path(OPERATIONS_DIR).join(format!("{op}.json"))
}

/// What became of operation `op` (readable without root).
pub fn operation(sys: &Sys, op: &str) -> OpState {
    if !valid_op(op) {
        return OpState::NotStarted;
    }
    let Ok(text) = std::fs::read_to_string(note_path(sys, op)) else { return OpState::NotStarted };
    read_note(&text)
}

/// This run of the machine (changes at every start; `None` where the
/// system doesn't say).
pub fn boot_id() -> Option<String> {
    std::fs::read_to_string("/proc/sys/kernel/random/boot_id").ok().map(|id| id.trim().to_string()).filter(|id| !id.is_empty())
}

fn read_note(text: &str) -> OpState {
    match serde_json::from_str::<Note>(text) {
        Ok(Note::Finished { outcome }) => OpState::Finished(outcome),
        Ok(Note::Running { pid, boot, .. }) if pid != 0 && !crate::companion_run::gone(pid) && (boot.is_none() || boot == boot_id()) => OpState::Running,
        _ => OpState::Interrupted,
    }
}

/// The operations noted, newest first: `(id, state)`.
pub fn operations(sys: &Sys) -> Vec<(String, OpState)> {
    let mut found: Vec<(std::time::SystemTime, String, OpState)> = std::fs::read_dir(sys.path(OPERATIONS_DIR))
        .into_iter()
        .flatten()
        .flatten()
        .filter_map(|e| {
            let op = e.file_name().to_str()?.strip_suffix(".json")?.to_string();
            let meta = e.metadata().ok().filter(|m| m.is_file())?;
            valid_op(&op).then_some(())?;
            Some((meta.modified().ok()?, op.clone(), operation(sys, &op)))
        })
        .collect();
    found.sort_by(|a, b| b.0.cmp(&a.0).then(b.1.cmp(&a.1)));
    found.into_iter().map(|(_, op, state)| (op, state)).collect()
}

/// The result printed for the caller.
#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct Outcome {
    pub ok: bool,
    pub backup: Option<String>,
    pub message: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub plan: Option<Plan>,
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A caller that stopped waiting learns from the note whether its
    /// operation runs, ended, or was cut short; anything else reads as not
    /// started.
    #[test]
    fn operations_say_whether_they_run_or_how_they_ended() {
        let dir = tempfile::tempdir().unwrap();
        let sys = Sys::under(dir.path());
        let op = new_op();
        assert!(valid_op(&op) && !valid_op("short") && !valid_op("../../etc/x"));
        assert!(matches!(operation(&sys, &op), OpState::NotStarted));
        let write = |op: &str, note: &Note| {
            std::fs::create_dir_all(sys.path(OPERATIONS_DIR)).unwrap();
            std::fs::write(note_path(&sys, op), serde_json::to_vec(note).unwrap()).unwrap();
        };
        write(&op, &Note::Running { pid: std::process::id(), started: 1, boot: boot_id() });
        assert!(matches!(operation(&sys, &op), OpState::Running));
        // Noted before the machine restarted: its pid is someone else's now.
        write(&op, &Note::Running { pid: std::process::id(), started: 1, boot: Some("an-earlier-start".into()) });
        assert!(matches!(operation(&sys, &op), OpState::Interrupted));
        let mut child = std::process::Command::new("true").spawn().unwrap();
        let dead = child.id();
        child.wait().unwrap();
        write(&op, &Note::Running { pid: dead, started: 1, boot: boot_id() });
        assert!(matches!(operation(&sys, &op), OpState::Interrupted), "its root side is gone");
        std::thread::sleep(std::time::Duration::from_millis(20));
        let later = format!("{op}-2");
        write(&later, &Note::Finished { outcome: Outcome { ok: true, backup: Some("20261216-101010-menu".into()), message: "done".into(), plan: None } });
        let OpState::Finished(o) = operation(&sys, &later) else { panic!() };
        assert_eq!(o.backup.as_deref(), Some("20261216-101010-menu"));
        std::fs::write(sys.path(OPERATIONS_DIR).join("not an op.json"), b"{}").unwrap();
        let listed: Vec<(String, &str)> = operations(&sys).iter().map(|(op, s)| (op.clone(), s.name())).collect();
        assert_eq!(listed, [(later, "finished"), (op, "interrupted")], "newest first, notes only");
    }
}
