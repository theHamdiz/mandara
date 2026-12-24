//! What was left to do when Studio closed in the middle of a batch: a
//! small file, so the library can offer to go on the next time.

use std::io::Read as _;
use std::path::Path;

use serde::{Deserialize, Serialize};

use super::queue::{Key, Work};
use super::store::Store;

/// Largest file read back.
const MAX_BYTES: u64 = 4 << 20;

/// A job that wasn't done.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Left {
    pub key: Key,
    pub work: Work,
    pub bytes: u64,
}

/// Notes `left` in `file`; nothing left takes the file away.
pub fn save(file: &Path, left: &[Left]) {
    if left.is_empty() {
        let _ = std::fs::remove_file(file);
        return;
    }
    let saved = serde_json::to_vec(left).map_err(anyhow::Error::from).and_then(|text| {
        if let Some(folder) = file.parent() {
            std::fs::create_dir_all(folder)?;
        }
        mandara_config::store::write_atomic(file, &text)
    });
    if let Err(e) = saved {
        tracing::warn!("fonts left to install: {e:#}");
    }
}

/// What `file` notes and nobody did since.
pub fn load(file: &Path, store: &Store) -> Vec<Left> {
    let mut text = Vec::new();
    let read = std::fs::File::open(file).and_then(|f| f.take(MAX_BYTES).read_to_end(&mut text));
    if read.is_err() {
        return Vec::new();
    }
    let mut left: Vec<Left> = serde_json::from_slice(&text).unwrap_or_default();
    left.retain(|job| match job.work {
        Work::Install => store.find(&job.key.source, &job.key.family).is_none(),
        Work::Remove => store.find(&job.key.source, &job.key.family).is_some(),
        Work::Import(_) => true,
    });
    left
}
