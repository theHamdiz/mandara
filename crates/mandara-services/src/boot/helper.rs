//! What the root side of Boot look keeps and answers: one record per
//! apply in its backup folder (readable by everyone, so Studio can offer
//! Restore), the theme folders it installed and the outcome it prints.
//! The root side itself is the `mandara-boot-look` companion's `admin`
//! command, run through pkexec from a root-owned copy.

use std::path::PathBuf;

use serde::{Deserialize, Serialize};

use super::plan::{Plan, Step};
use super::{BACKUP_DIR, Sys};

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

/// The result printed for the caller.
#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct Outcome {
    pub ok: bool,
    pub backup: Option<String>,
    pub message: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub plan: Option<Plan>,
}
