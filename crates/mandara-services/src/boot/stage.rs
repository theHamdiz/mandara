//! The user side's files: themes downloaded, imported or made from your
//! image are prepared in Mandara's cache (`~/.cache/mandara/boot/`) by the
//! `mandara-boot-look` companion, checked there and handed to the root
//! side by path.

use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};

use super::plan::Staged;
use super::theme::Kind;

/// Largest download accepted (every catalog file is far below it).
pub const MAX_DOWNLOAD: u64 = 64 << 20;

/// Where staged themes live.
#[derive(Clone, Debug)]
pub struct Env {
    pub root: PathBuf,
}

impl Env {
    pub fn current() -> Self {
        Self { root: mandara_config::paths::cache_dir().join("boot") }
    }

    pub fn under(root: &Path) -> Self {
        Self { root: root.to_path_buf() }
    }

    pub fn downloads(&self) -> PathBuf {
        self.root.join("downloads")
    }

    /// Staged theme folders, by kind.
    pub fn stage(&self, kind: Kind) -> PathBuf {
        self.root.join("stage").join(match kind {
            Kind::Grub => "grub",
            Kind::Refind => "refind",
            Kind::Plymouth => "plymouth",
        })
    }

    pub fn wallpaper(&self) -> PathBuf {
        self.root.join("stage/limine/wallpaper.png")
    }

    pub fn requests(&self) -> PathBuf {
        self.root.join("requests")
    }

    /// A fresh scratch folder name for this process.
    pub fn scratch(&self) -> PathBuf {
        self.root.join(format!("unpack-{}-{}", std::process::id(), std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map(|d| d.as_nanos()).unwrap_or(0)))
    }
}

/// The staged folder of `name` (`None` when not staged yet).
pub fn staged(env: &Env, kind: Kind, name: &str) -> Option<PathBuf> {
    let dir = env.stage(kind).join(name);
    (super::valid_name(name) && dir.is_dir()).then_some(dir)
}

/// What an import found.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Imported {
    pub kind: Kind,
    pub staged: Staged,
}

/// Remembers the picture "Use my image" last used (Studio offers it again).
pub fn remember_image(env: &Env, path: &Path) {
    if path.is_absolute() && std::fs::create_dir_all(&env.root).is_ok() {
        let _ = std::fs::write(env.root.join("last-image"), path.as_os_str().as_encoded_bytes());
    }
}

/// The picture "Use my image" last used, if it still exists.
pub fn last_image(env: &Env) -> Option<PathBuf> {
    use std::os::unix::ffi::OsStringExt as _;
    let bytes = std::fs::read(env.root.join("last-image")).ok()?;
    // Written as the path's own bytes: any name comes back as it was.
    let path = PathBuf::from(std::ffi::OsString::from_vec(bytes));
    (path.is_absolute() && path.is_file()).then_some(path)
}

/// What "Use my image" staged.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct FromImage {
    pub splash: Staged,
    pub grub: Staged,
    #[serde(with = "mandara_version::wire_path")]
    pub wallpaper: PathBuf,
}
