//! Push Mandara's typefaces to the desktop (opt-in): fontconfig aliases,
//! GTK / gsettings, Qt (qt5ct / qt6ct) and KDE (`kdeglobals`). Web browsers
//! on Linux follow fontconfig, so the browsers toggle shares that drop-in.
//!
//! Writes are recorded in `~/.config/mandara/generated/font-sync.json` and
//! restored when a target (or the master switch) is turned off, the same
//! way icon-theme apply works: a key someone changed since Mandara set it
//! is left alone.

use std::os::fd::{AsRawFd as _, FromRawFd as _, OwnedFd};
use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};
use sha2::Digest as _;

use crate::icons::apply::{ini_get, ini_set};

/// Record of what Mandara last wrote for system fonts.
const RECORD_FILE: &str = "font-sync.json";
/// Drop-in under `~/.config/fontconfig/conf.d/`.
const FONTCONFIG_REL: &str = "fontconfig/conf.d/50-mandara-fonts.conf";
/// Marker comment written inside Mandara's managed fontconfig drop-in.
const FONTCONFIG_MARKER: &str = "<!-- Mandara: Studio → Typography → System fonts. -->";
/// Target prefix in `font-sync.json` for Flatpak per-app fontconfig drop-ins.
const FLATPAK_PREFIX: &str = "flatpak:";
/// Prefix for SHA-256 content fingerprints stored in `Before::written`.
const DIGEST_PREFIX: &str = "sha256:";
/// Maximum bytes read from a single fontconfig or record file.
const MAX_TEXT_FILE_BYTES: u64 = 4 * 1024 * 1024;
/// Most bytes of a Fontconfig drop-in larger than [`MAX_TEXT_FILE_BYTES`]
/// that are hashed (in fixed memory) to tell whether Mandara wrote it: an
/// older build could write one that large, and it must still restore.
const MAX_DIGEST_BYTES: u64 = 256 * 1024 * 1024;
/// How long font-sync waits on an advisory cross-process record lock.
const LOCK_TIMEOUT: std::time::Duration = std::time::Duration::from_secs(30);
/// Polling step while waiting for another process holding the font-sync lock.
const LOCK_RETRY: std::time::Duration = std::time::Duration::from_millis(10);
/// Point size used for GTK / Qt / KDE desktop fonts (shell scale is separate).
const POINT_SIZE: u32 = 11;
const GSETTINGS_SCHEMA: &str = "org.gnome.desktop.interface";
/// POSIX sticky bit (`S_ISVTX`).
const STICKY_BIT: u32 = 0o1000;
/// Owner uid of `root`.
const ROOT_UID: u32 = 0;

/// Writability status of `~/.config/fontconfig/conf.d/50-mandara-fonts.conf`.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum FontconfigAccess {
    /// Current account can create, overwrite, and remove the drop-in directly.
    Writable,
    /// An existing directory or sticky-protected file is owned by `root`.
    OwnedByRoot { path: PathBuf },
    /// Blocked without `root` ownership (e.g. an externally managed symlink,
    /// a regular file where a directory belongs, or user read-only mode).
    NotWritable { path: PathBuf, reason: String },
    /// Blocked path also holds an untracked or externally edited custom file
    /// that Mandara refuses to overwrite even with elevation.
    PreservedCustom { path: PathBuf },
}

/// Failure from applying or restoring system font settings.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct SyncError {
    pub message: String,
    /// Whether an operation on the host Fontconfig drop-in itself failed.
    pub host_fontconfig_failed: bool,
}

impl std::fmt::Display for SyncError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(&self.message)
    }
}

impl SyncError {
    fn other(message: impl Into<String>) -> Self {
        Self { message: message.into(), host_fontconfig_failed: false }
    }
}

/// What elevated action Studio/CLI needs for a blocked fontconfig drop-in.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum FontconfigNeed {
    Apply,
    Restore,
}

/// Actionable diagnosis when `fontconfig` cannot be updated unprivileged.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct FontconfigNotice {
    pub access: FontconfigAccess,
    pub need: FontconfigNeed,
}

/// Which desktop targets to write.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Targets {
    pub fontconfig: bool,
    pub gtk: bool,
    pub qt: bool,
    pub kde: bool,
    /// Same fontconfig aliases browsers honour on Linux.
    pub browsers: bool,
}

impl Targets {
    pub fn any(self) -> bool {
        self.fontconfig || self.gtk || self.qt || self.kde || self.browsers
    }

    pub fn wants_fontconfig(self) -> bool {
        self.fontconfig || self.browsers
    }
}

fn default_arabic() -> String {
    mandara_config::TypographyConfig::default().arabic_font
}

fn normalize_fallbacks(list: &[String]) -> Vec<String> {
    let mut out: Vec<String> = Vec::new();
    for raw in list {
        let trimmed = raw.trim();
        if trimmed.is_empty() || out.iter().any(|existing| existing.eq_ignore_ascii_case(trimmed)) {
            continue;
        }
        out.push(trimmed.to_string());
    }
    out
}

/// Families Mandara pushes to the desktop.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Families {
    pub ui: String,
    pub display: String,
    #[serde(default = "default_arabic")]
    pub arabic: String,
    pub mono: String,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub fallback: Vec<String>,
}

impl Families {
    pub fn from_typography(t: &mandara_config::TypographyConfig) -> Self {
        Self {
            ui: t.ui_font.trim().to_string(),
            display: t.display_font.trim().to_string(),
            arabic: t.arabic_font.trim().to_string(),
            mono: t.mono_font.trim().to_string(),
            fallback: normalize_fallbacks(&t.fallback_fonts),
        }
    }

    /// Trims leading/trailing whitespace on every family while keeping empty
    /// `arabic` intact (meaning no Arabic fallback override).
    pub fn normalized(&self) -> Self {
        Self {
            ui: self.ui.trim().to_string(),
            display: self.display.trim().to_string(),
            arabic: self.arabic.trim().to_string(),
            mono: self.mono.trim().to_string(),
            fallback: normalize_fallbacks(&self.fallback),
        }
    }

    fn gtk_ui(&self) -> String {
        format!("{} {POINT_SIZE}", self.ui)
    }

    fn gtk_mono(&self) -> String {
        format!("{} {POINT_SIZE}", self.mono)
    }

    fn gtk_document(&self) -> String {
        format!("{} {POINT_SIZE}", self.display)
    }

    /// A qt5ct / qt6ct font string. qt5ct and qt6ct read their files with
    /// `QSettings`, which splits an unquoted value at every comma into a
    /// string list, so the whole Qt font string is written as one quoted
    /// INI string. (`kdeglobals` is read by KConfig, which keeps the commas:
    /// [`Self::kde_font`] stays unquoted.)
    fn qt_font(&self, family: &str) -> String {
        ini_quote(&format!("{family},{POINT_SIZE},-1,5,50,0,0,0,0,0"))
    }

    fn kde_font(&self, family: &str) -> String {
        format!("{family},{POINT_SIZE},-1,5,50,0,0,0,0,0")
    }
}

/// `value` as one quoted `QSettings` INI string: backslashes, quotes and line
/// breaks escaped so nothing in it can end the string or the line.
fn ini_quote(value: &str) -> String {
    let mut out = String::with_capacity(value.len() + 2);
    out.push('"');
    for c in value.chars() {
        match c {
            '\\' => out.push_str("\\\\"),
            '"' => out.push_str("\\\""),
            '\n' => out.push_str("\\n"),
            '\r' => out.push_str("\\r"),
            c => out.push(c),
        }
    }
    out.push('"');
    out
}

/// One file or gsettings key Mandara touched.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Before {
    /// Relative config path, `fontconfig`, or a `gsettings:<key>` id.
    pub target: String,
    /// Which Studio target owns this write (`fontconfig` covers browsers).
    pub group: String,
    pub value: Option<String>,
    #[serde(default)]
    pub created: bool,
    /// What Mandara last successfully wrote here. Restore compares the
    /// target against this, not the current families, which may have moved
    /// on (or failed to land) since.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub written: Option<String>,
    /// Digest staged right before an elevated drop-in write so either the old
    /// or newly written body stays recognizable if interrupted before commit.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub pending_written: Option<String>,
}

fn is_zero(v: &u64) -> bool {
    *v == 0
}

#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Record {
    #[serde(default, skip_serializing_if = "is_zero")]
    pub tx_id: u64,
    pub families: Option<Families>,
    pub before: Vec<Before>,
}

#[derive(Clone, Debug)]
pub struct ApplyEnv {
    pub config: PathBuf,
    pub record: PathBuf,
    /// Optional `~/.var/app` root so Flatpak apps inherit Mandara's fontconfig drop-in.
    pub flatpak_apps: Option<PathBuf>,
}

impl ApplyEnv {
    pub fn current() -> Self {
        Self {
            config: dirs::config_dir().unwrap_or_else(|| dirs::home_dir().unwrap_or_default().join(".config")),
            record: mandara_config::paths::generated_dir().join(RECORD_FILE),
            flatpak_apps: dirs::home_dir().map(|h| h.join(".var/app")),
        }
    }

    pub fn under(root: &Path) -> Self {
        Self { config: root.join("config"), record: root.join(RECORD_FILE), flatpak_apps: None }
    }
}

#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize)]
pub struct Report {
    pub changed: Vec<String>,
    pub kept: Vec<String>,
}

/// Outcome of reading one gsettings key.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum GsettingsRead {
    /// Schema/key present with this value.
    Value(String),
    /// gsettings / schema unavailable — skip this target.
    Unavailable,
    /// No schemas could be found at all: nothing can be read or written now,
    /// but a value to put back later is still worth keeping.
    NoSchemas,
}

/// `gsettings` for the three interface font keys.
pub trait FontGsettings {
    fn get(&self, key: &str) -> Result<GsettingsRead, String>;
    fn set(&self, key: &str, value: &str) -> bool;
}

pub struct FontGsettingsCommand;

impl FontGsettings for FontGsettingsCommand {
    fn get(&self, key: &str) -> Result<GsettingsRead, String> {
        let out = match std::process::Command::new(crate::gsettings::program())
            .args(["get", GSETTINGS_SCHEMA, key])
            .stdin(std::process::Stdio::null())
            .stderr(std::process::Stdio::piped())
            .output()
        {
            Ok(out) => out,
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(GsettingsRead::Unavailable),
            Err(e) => return Err(format!("gsettings get {GSETTINGS_SCHEMA} {key}: {e}")),
        };
        if out.status.success() {
            return Ok(GsettingsRead::Value(unquote(String::from_utf8_lossy(&out.stdout).trim())));
        }
        let err = String::from_utf8_lossy(&out.stderr);
        // Missing schema / key: treat as unavailable so apply/restore skip it.
        if err.contains("No schemas installed") {
            return Ok(GsettingsRead::NoSchemas);
        }
        if err.contains("No such schema") || err.contains("does not contain") || err.contains("No such key") {
            return Ok(GsettingsRead::Unavailable);
        }
        Err(format!("gsettings get {GSETTINGS_SCHEMA} {key} failed: {}", err.trim()))
    }

    fn set(&self, key: &str, value: &str) -> bool {
        std::process::Command::new(crate::gsettings::program())
            .args(["set", GSETTINGS_SCHEMA, key, value])
            .stdin(std::process::Stdio::null())
            .stdout(std::process::Stdio::null())
            .stderr(std::process::Stdio::null())
            .status()
            .is_ok_and(|s| s.success())
    }
}

fn unquote(s: &str) -> String {
    s.strip_prefix('\'').and_then(|s| s.strip_suffix('\'')).unwrap_or(s).to_string()
}

/// Advisory cross-process and cross-thread lock guarding `font-sync.json`
/// read-modify-write cycles and target mutations.
struct RecordLock {
    _file: std::fs::File,
}

impl RecordLock {
    fn lock_path(record: &Path) -> PathBuf {
        let mut os = record.as_os_str().to_os_string();
        os.push(".lock");
        PathBuf::from(os)
    }

    fn acquire_file(file: std::fs::File, path: &Path) -> Result<Self, String> {
        let deadline = std::time::Instant::now() + LOCK_TIMEOUT;
        loop {
            match file.try_lock() {
                Ok(()) => return Ok(Self { _file: file }),
                Err(std::fs::TryLockError::Error(e)) => return Err(format!("{}: {e}", path.display())),
                Err(std::fs::TryLockError::WouldBlock) if std::time::Instant::now() >= deadline => {
                    return Err(format!("{}: timed out waiting for another font-sync writer", path.display()));
                }
                Err(std::fs::TryLockError::WouldBlock) => std::thread::sleep(LOCK_RETRY),
            }
        }
    }

    fn exclusive(record: &Path) -> Result<Self, String> {
        use std::os::unix::fs::OpenOptionsExt as _;

        let lock_path = Self::lock_path(record);
        if let Some(dir) = lock_path.parent() {
            std::fs::create_dir_all(dir).map_err(|e| format!("{}: {e}", dir.display()))?;
        }
        let file = std::fs::OpenOptions::new()
            .read(true)
            .write(true)
            .create(true)
            .truncate(false)
            .custom_flags(libc::O_NOFOLLOW | libc::O_CLOEXEC)
            .open(&lock_path)
            .map_err(|e| format!("{}: {e}", lock_path.display()))?;
        Self::acquire_file(file, &lock_path)
    }

    fn if_present(record: &Path) -> Result<Option<Self>, String> {
        use std::os::unix::fs::OpenOptionsExt as _;

        let lock_path = Self::lock_path(record);
        match std::fs::OpenOptions::new()
            .read(true)
            .write(true)
            .custom_flags(libc::O_NOFOLLOW | libc::O_CLOEXEC)
            .open(&lock_path)
        {
            Ok(file) => Self::acquire_file(file, &lock_path).map(Some),
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(None),
            Err(_) => {
                // If only read access exists (e.g. unwritable test dir), try a shared lock.
                match std::fs::OpenOptions::new()
                    .read(true)
                    .custom_flags(libc::O_NOFOLLOW | libc::O_CLOEXEC)
                    .open(&lock_path)
                {
                    Ok(file) => Self::acquire_file(file, &lock_path).map(Some),
                    Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(None),
                    Err(e) => Err(format!("{}: {e}", lock_path.display())),
                }
            }
        }
    }
}

/// Reads a regular, non-symlink file into a string without following symlinks.
fn read_regular_text(path: &Path) -> Result<Option<String>, String> {
    use std::io::Read as _;
    use std::os::unix::fs::OpenOptionsExt as _;

    match std::fs::symlink_metadata(path) {
        Ok(meta) => {
            if meta.file_type().is_symlink() {
                return Err(format!("{}: symlink not allowed", path.display()));
            }
            if !meta.is_file() {
                return Err(format!("{}: not a regular file", path.display()));
            }
        }
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(None),
        Err(e) => return Err(format!("{}: {e}", path.display())),
    }
    let file = match std::fs::OpenOptions::new()
        .read(true)
        .custom_flags(libc::O_NOFOLLOW | libc::O_CLOEXEC | libc::O_NONBLOCK)
        .open(path)
    {
        Ok(f) => f,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(None),
        Err(e) => return Err(format!("{}: {e}", path.display())),
    };
    let meta = file.metadata().map_err(|e| format!("{}: {e}", path.display()))?;
    if !meta.is_file() {
        return Err(format!("{}: not a regular file", path.display()));
    }
    if meta.len() > MAX_TEXT_FILE_BYTES {
        return Err(format!("{}: file exceeds maximum size", path.display()));
    }
    let mut text = String::new();
    file.take(MAX_TEXT_FILE_BYTES + 1)
        .read_to_string(&mut text)
        .map_err(|e| format!("{}: {e}", path.display()))?;
    Ok(Some(text))
}

/// A Fontconfig drop-in as a bounded reader sees it: its text, or only its
/// digest when it is larger than [`MAX_TEXT_FILE_BYTES`].
enum Plain {
    Text(String),
    Large { sha256: String },
}

impl Plain {
    fn disk(&self) -> Disk<'_> {
        match self {
            Self::Text(text) => Disk::Text(text),
            Self::Large { sha256 } => Disk::Sha256(sha256),
        }
    }

    /// The text, or why there is none.
    fn text(self, label: &Path) -> Result<String, String> {
        match self {
            Self::Text(text) => Ok(text),
            Self::Large { .. } => Err(format!("{}: file exceeds maximum size", label.display())),
        }
    }
}

/// What a Fontconfig file holds, to compare against what Mandara wrote.
#[derive(Clone, Copy)]
enum Disk<'a> {
    Text(&'a str),
    /// A file too large to read whole: its SHA-256, in hex.
    Sha256(&'a str),
}

impl Disk<'_> {
    /// Whether the file holds exactly `text`.
    fn holds(self, text: &str) -> bool {
        match self {
            Self::Text(disk) => disk == text,
            Self::Sha256(hex) => sha256_hex(text.as_bytes()) == hex,
        }
    }

    /// Whether the file's SHA-256 is `hex`.
    fn has_digest(self, hex: &str) -> bool {
        match self {
            Self::Text(disk) => sha256_hex(disk.as_bytes()) == hex,
            Self::Sha256(disk) => disk == hex,
        }
    }

    /// The file's digest as `Before::written` keeps it.
    fn tag(self) -> String {
        match self {
            Self::Text(disk) => digest_tag(disk),
            Self::Sha256(hex) => format!("{DIGEST_PREFIX}{hex}"),
        }
    }
}

/// Reads the regular file behind `file` (`len` bytes by its metadata): its
/// text up to [`MAX_TEXT_FILE_BYTES`], else, when the caller can use one
/// (`digest`), its SHA-256 streamed in fixed memory up to
/// [`MAX_DIGEST_BYTES`]. Past that it is an error, given before reading.
fn plain_from(file: std::fs::File, len: u64, label: &Path, digest: bool) -> Result<Plain, String> {
    use std::io::Read as _;

    if len > MAX_DIGEST_BYTES || (len > MAX_TEXT_FILE_BYTES && !digest) {
        return Err(format!("{}: file exceeds maximum size", label.display()));
    }
    if len <= MAX_TEXT_FILE_BYTES {
        let mut text = String::new();
        file.take(MAX_TEXT_FILE_BYTES + 1)
            .read_to_string(&mut text)
            .map_err(|e| format!("{}: {e}", label.display()))?;
        return Ok(Plain::Text(text));
    }
    let mut hasher = sha2::Sha256::new();
    let mut reader = file.take(MAX_DIGEST_BYTES + 1);
    let mut buf = vec![0u8; 64 * 1024];
    let mut total = 0u64;
    loop {
        let n = reader.read(&mut buf).map_err(|e| format!("{}: {e}", label.display()))?;
        if n == 0 {
            break;
        }
        total = total.saturating_add(u64::try_from(n).unwrap_or(u64::MAX));
        if total > MAX_DIGEST_BYTES {
            return Err(format!("{}: file exceeds maximum size", label.display()));
        }
        hasher.update(&buf[..n]);
    }
    let mut sha256 = String::with_capacity(64);
    for b in hasher.finalize() {
        use std::fmt::Write as _;
        let _ = write!(sha256, "{b:02x}");
    }
    Ok(Plain::Large { sha256 })
}

/// [`read_regular_text`] for a Fontconfig drop-in, which an older build may
/// have written larger than the text cap: such a file comes back as its
/// digest, so restore can still tell it is Mandara's. `digest`: whether
/// such a digest is any use to the caller (when not, too large is an error).
fn read_plain(path: &Path, digest: bool) -> Result<Option<Plain>, String> {
    use std::os::unix::fs::OpenOptionsExt as _;

    match std::fs::symlink_metadata(path) {
        Ok(meta) => {
            if meta.file_type().is_symlink() {
                return Err(format!("{}: symlink not allowed", path.display()));
            }
            if !meta.is_file() {
                return Err(format!("{}: not a regular file", path.display()));
            }
        }
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(None),
        Err(e) => return Err(format!("{}: {e}", path.display())),
    }
    let file = match std::fs::OpenOptions::new()
        .read(true)
        .custom_flags(libc::O_NOFOLLOW | libc::O_CLOEXEC | libc::O_NONBLOCK)
        .open(path)
    {
        Ok(f) => f,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(None),
        Err(e) => return Err(format!("{}: {e}", path.display())),
    };
    let meta = file.metadata().map_err(|e| format!("{}: {e}", path.display()))?;
    if !meta.is_file() {
        return Err(format!("{}: not a regular file", path.display()));
    }
    plain_from(file, meta.len(), path, digest).map(Some)
}

/// The ownership record; `Ok(None)` only when there is none. An unreadable
/// or corrupt record is an error, so its saved originals are never dropped.
fn load(path: &Path) -> Result<Option<Record>, String> {
    let Some(text) = read_regular_text(path)? else {
        return Ok(None);
    };
    serde_json::from_str(&text).map(Some).map_err(|e| format!("{}: {e}", path.display()))
}

fn sha256_hex(bytes: &[u8]) -> String {
    use std::fmt::Write as _;

    let digest = sha2::Sha256::digest(bytes);
    let mut out = String::with_capacity(digest.len() * 2);
    for b in digest {
        let _ = write!(out, "{b:02x}");
    }
    out
}

fn digest_tag(text: &str) -> String {
    format!("{DIGEST_PREFIX}{}", sha256_hex(text.as_bytes()))
}

fn write(path: &Path, text: &str) -> Result<(), String> {
    if let Some(dir) = path.parent() {
        std::fs::create_dir_all(dir).map_err(|e| format!("{}: {e}", dir.display()))?;
    }
    mandara_config::write_atomic(path, text.as_bytes()).map_err(|e| format!("{e:#}"))
}

fn serialize_record_bounded(label: &Path, record: &Record) -> Result<String, String> {
    let text = serde_json::to_string_pretty(record).map_err(|e| e.to_string())?;
    if u64::try_from(text.len()).unwrap_or(u64::MAX) > MAX_TEXT_FILE_BYTES {
        return Err(format!("{}: ownership record exceeds maximum size", label.display()));
    }
    Ok(text)
}

fn save_record(env: &ApplyEnv, record: &Record) -> Result<(), String> {
    let text = serialize_record_bounded(&env.record, record)?;
    write(&env.record, &text)
}

/// Unicode ranges covering the Arabic script (Arabic, Supplement, Extended-A/B,
/// and Presentation Forms A/B) so Fontconfig detects Arabic-character queries
/// independently of locale `lang=`.
const ARABIC_SCRIPT_RANGES: &[std::ops::RangeInclusive<u32>] = &[
    0x0600..=0x06FF,
    0x0750..=0x077F,
    0x0870..=0x08FF,
    0xFB50..=0xFBB1,
    0xFBD3..=0xFD3F,
    0xFD50..=0xFD8F,
    0xFD92..=0xFDC7,
    0xFDF0..=0xFDFF,
    0xFE70..=0xFEFC,
];

fn fontconfig_body(f: &Families) -> String {
    use std::fmt::Write as _;

    let ui_trimmed = f.ui.trim();
    let ui = xml_escape(ui_trimmed);
    let display = xml_escape(f.display.trim());
    let mono_trimmed = f.mono.trim();
    let mono = xml_escape(mono_trimmed);
    let arabic_trimmed = f.arabic.trim();
    let arabic = xml_escape(arabic_trimmed);
    let arabic_slot = if arabic.is_empty() { String::new() } else { format!("<family>{arabic}</family>") };
    let fallback_list: Vec<String> = normalize_fallbacks(&f.fallback)
        .into_iter()
        .filter(|fam| {
            !fam.eq_ignore_ascii_case(ui_trimmed)
                && (arabic_trimmed.is_empty() || !fam.eq_ignore_ascii_case(arabic_trimmed))
        })
        .collect();
    let fallback_slots: String = fallback_list
        .iter()
        .map(|fam| format!("<family>{}</family>", xml_escape(fam)))
        .collect();

    let mut out = format!(
        concat!(
            "<?xml version=\"1.0\"?>\n",
            "<!DOCTYPE fontconfig SYSTEM \"urn:fontconfig:fonts.dtd\">\n",
            "<!-- Mandara: Studio → Typography → System fonts. -->\n",
            "<fontconfig>\n",
            "  <alias binding=\"strong\">\n",
            "    <family>sans-serif</family>\n",
            "    <prefer><family>{ui}</family>{arabic_slot}{fallback_slots}</prefer>\n",
            "  </alias>\n",
            "  <alias binding=\"strong\">\n",
            "    <family>serif</family>\n",
            "    <prefer><family>{display}</family>{arabic_slot}</prefer>\n",
            "  </alias>\n",
            "  <alias binding=\"strong\">\n",
            "    <family>monospace</family>\n",
            "    <prefer><family>{mono}</family>{arabic_slot}</prefer>\n",
            "  </alias>\n",
            "  <alias binding=\"strong\">\n",
            "    <family>system-ui</family>\n",
            "    <prefer><family>{ui}</family>{arabic_slot}{fallback_slots}</prefer>\n",
            "  </alias>\n",
        ),
        ui = ui,
        display = display,
        mono = mono,
        arabic_slot = arabic_slot,
        fallback_slots = fallback_slots,
    );

    if !arabic_trimmed.is_empty() {
        // Trigger the Arabic override only when Arabic characters are actually
        // selected in `charset`, never on `lang=ar` alone (so Latin-only
        // requests such as monospace faces in Arabic locales stay intact, while
        // Arabic characters under any locale still prefer the configured
        // Arabic family ahead of covering Latin faces like DejaVu Sans).
        // Explicit Arabic calligraphy/scripture fonts keep priority.
        //
        // Asked as "does taking the Arabic characters away change the set?",
        // one flat expression. Never one check per character: Fontconfig
        // evaluates nested expressions recursively, and browsers match fonts
        // on threads with small stacks, so 1,186 nested `<or>` crashed Firefox.
        out.push_str(
            "  <match target=\"pattern\">\n\
             \x20   <test name=\"family\" qual=\"all\" compare=\"not_eq\"><string>Amiri</string></test>\n\
             \x20   <test name=\"family\" qual=\"all\" compare=\"not_eq\"><string>Amiri Quran</string></test>\n\
             \x20   <test name=\"family\" qual=\"all\" compare=\"not_eq\"><string>Scheherazade New</string></test>\n\
             \x20   <edit name=\"mandara_ar\" mode=\"assign\">\n\
             \x20     <not_eq>\n\
             \x20       <minus>\n\
             \x20         <name>charset</name>\n\
             \x20         <charset>\n",
        );
        for range in ARABIC_SCRIPT_RANGES {
            let _ = writeln!(out, "            <range><int>0x{:04x}</int><int>0x{:04x}</int></range>", range.start(), range.end());
        }
        let _ = writeln!(
            out,
            concat!(
                "          </charset>\n",
                "        </minus>\n",
                "        <name>charset</name>\n",
                "      </not_eq>\n",
                "    </edit>\n",
                "  </match>\n",
                "  <match target=\"pattern\">\n",
                "    <test name=\"mandara_ar\"><bool>true</bool></test>\n",
                "    <edit name=\"family\" mode=\"prepend\" binding=\"strong\"><string>{arabic}</string></edit>\n",
                "  </match>"
            ),
            arabic = arabic,
        );
    }

    // Append Arabic and user fallback families strongly to the UI face in one
    // `<edit>` so Fontconfig's `mode="append"` preserves `arabic` ahead of
    // `fallback_list` (separate append blocks reverse order right after `ui`).
    let mut ui_appends = String::new();
    if !arabic_trimmed.is_empty() && !ui_trimmed.eq_ignore_ascii_case(arabic_trimmed) {
        let _ = write!(ui_appends, "<string>{arabic}</string>");
    }
    for fam in &fallback_list {
        let _ = write!(ui_appends, "<string>{}</string>", xml_escape(fam));
    }
    if !ui_trimmed.is_empty() && !ui_appends.is_empty() {
        if fallback_list.is_empty() {
            let _ = writeln!(
                out,
                "  <match target=\"pattern\">\n    <test name=\"family\" compare=\"eq\"><string>{ui}</string></test>\n    <edit name=\"family\" mode=\"append\" binding=\"strong\">{ui_appends}</edit>\n  </match>",
            );
        } else {
            // Keep proportional user fallbacks out of `serif` and `monospace`
            // queries (including when `ui` shares a family with `arabic`,
            // `display`, or `mono`, or when `mandara_ar` prepends `arabic`).
            let mut guards = String::from(
                "    <test name=\"family\" qual=\"all\" compare=\"not_eq\"><string>serif</string></test>\n    <test name=\"family\" qual=\"all\" compare=\"not_eq\"><string>monospace</string></test>\n",
            );
            if !mono_trimmed.is_empty() && !mono_trimmed.eq_ignore_ascii_case(ui_trimmed) {
                let _ = writeln!(
                    guards,
                    "    <test name=\"family\" qual=\"all\" compare=\"not_eq\"><string>{mono}</string></test>",
                );
            }
            let _ = writeln!(
                out,
                "  <match target=\"pattern\">\n{guards}    <test name=\"family\" compare=\"eq\"><string>{ui}</string></test>\n    <edit name=\"family\" mode=\"append\" binding=\"strong\">{ui_appends}</edit>\n  </match>",
            );
        }
    }

    if !arabic_trimmed.is_empty() {
        // Append the Arabic fallback strongly to display/mono/common desktop faces
        // so queries without an explicit Arabic `charset` still fall back to it
        // when the primary face lacks Arabic glyphs.
        let mut seen: Vec<&str> = if ui_trimmed.is_empty() { Vec::new() } else { vec![ui_trimmed] };
        for fam in [f.display.as_str(), f.mono.as_str(), "Adwaita Sans", "Cantarell", "DejaVu Sans", "Noto Sans"] {
            let trimmed = fam.trim();
            if trimmed.is_empty() || trimmed.eq_ignore_ascii_case(arabic_trimmed) || seen.iter().any(|s| s.eq_ignore_ascii_case(trimmed)) {
                continue;
            }
            seen.push(trimmed);
            let esc = xml_escape(trimmed);
            let _ = writeln!(
                out,
                "  <match target=\"pattern\">\n    <test name=\"family\" compare=\"eq\"><string>{esc}</string></test>\n    <edit name=\"family\" mode=\"append\" binding=\"strong\"><string>{arabic}</string></edit>\n  </match>",
            );
        }
    }

    out.push_str("</fontconfig>\n");
    out
}

/// Legacy drop-in body emitted before the expanded Arabic script rules; used
/// during `restore` when migrating a pending `written: None` entry from that build.
fn legacy_fontconfig_body(f: &Families) -> String {
    format!(
        concat!(
            "<?xml version=\"1.0\"?>\n",
            "<!DOCTYPE fontconfig SYSTEM \"urn:fontconfig:fonts.dtd\">\n",
            "{marker}\n",
            "<fontconfig>\n",
            "  <alias>\n",
            "    <family>sans-serif</family>\n",
            "    <prefer><family>{ui}</family></prefer>\n",
            "  </alias>\n",
            "  <alias>\n",
            "    <family>serif</family>\n",
            "    <prefer><family>{display}</family></prefer>\n",
            "  </alias>\n",
            "  <alias>\n",
            "    <family>monospace</family>\n",
            "    <prefer><family>{mono}</family></prefer>\n",
            "  </alias>\n",
            "</fontconfig>\n"
        ),
        marker = FONTCONFIG_MARKER,
        ui = xml_escape(&f.ui),
        display = xml_escape(&f.display),
        mono = xml_escape(&f.mono),
    )
}

fn matches_written_fontconfig(written: Option<&str>, on_disk: Disk<'_>, applied: Option<&Families>) -> bool {
    match written {
        Some(expected) => match expected.strip_prefix(DIGEST_PREFIX) {
            Some(hex) => on_disk.has_digest(hex),
            None => on_disk.holds(expected),
        },
        None => applied.is_some_and(|f| on_disk.holds(&fontconfig_body(f)) || on_disk.holds(&legacy_fontconfig_body(f))),
    }
}

fn matches_before_fontconfig(before: &Before, on_disk: Disk<'_>, applied: Option<&Families>) -> bool {
    before
        .pending_written
        .as_deref()
        .is_some_and(|pending| matches_written_fontconfig(Some(pending), on_disk, applied))
        || matches_written_fontconfig(before.written.as_deref(), on_disk, applied)
}

fn xml_escape(s: &str) -> String {
    s.replace('&', "&amp;").replace('<', "&lt;").replace('>', "&gt;").replace('"', "&quot;")
}

fn remember(record: &mut Record, target: &str, group: &str, value: Option<String>, created: bool) {
    if !record.before.iter().any(|b| b.target == target) {
        record.before.push(Before { target: target.into(), group: group.into(), value, created, written: None, pending_written: None });
    }
}

/// Sets `written` in memory without touching disk. Returns `true` if changed.
fn set_written_in_mem(record: &mut Record, target: &str, value: &str) -> bool {
    match record.before.iter_mut().find(|b| b.target == target) {
        Some(before) if before.written.as_deref() != Some(value) || before.pending_written.is_some() => {
            before.written = Some(value.into());
            before.pending_written = None;
            true
        }
        _ => false,
    }
}

/// Notes in memory that `value` is about to be written to recorded `target`
/// (`pending_written`), unless Mandara's last write there was `value`
/// already. Persisted before the write, it lets restore recognise the
/// target either way when the write is interrupted before
/// [`set_written_in_mem`] records it. An earlier note that `holds` says is
/// there now (a write that landed but was never recorded) becomes Mandara's
/// last write first. Returns `None` if the record is unchanged, otherwise
/// whether such a landed write became the last one. A note whose write
/// then fails stays: restore only ever accepts it as Mandara's.
fn stage_in_mem(record: &mut Record, target: &str, value: &str, holds: impl Fn(&str) -> bool) -> Option<bool> {
    let before = record.before.iter_mut().find(|b| b.target == target)?;
    if before.written.as_deref() == Some(value) || before.pending_written.as_deref() == Some(value) {
        return None;
    }
    let promoted = match before.pending_written.take().filter(|pending| holds(pending)) {
        Some(landed) => {
            before.written = Some(landed);
            true
        }
        None => false,
    };
    before.pending_written = Some(value.into());
    Some(promoted)
}

/// Records that `target` now holds `value` from Mandara; persists the
/// record when that changed what it says.
fn mark_written(env: &ApplyEnv, record: &mut Record, target: &str, value: &str) -> Result<(), String> {
    if set_written_in_mem(record, target, value) {
        checkpoint(env, record)
    } else {
        Ok(())
    }
}

#[derive(Serialize, Deserialize)]
#[serde(tag = "op")]
enum JournalOp {
    Remember { before: Before },
    Written { target: String, written: String },
    /// `pending` is about to be written to `target` (see [`stage_in_mem`]);
    /// `landed`, an earlier staged write found there, is Mandara's last.
    Stage {
        target: String,
        pending: String,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        landed: Option<String>,
    },
    Forget { target: String },
}

#[derive(Serialize, Deserialize)]
struct JournalLine {
    generation: u64,
    #[serde(flatten)]
    op: JournalOp,
}

/// Append-only $O(1)$ per-target journal used during bulk Flatpak updates so
/// each app update never re-serializes prior entries in `font-sync.json`.
struct RecordJournal {
    path: PathBuf,
    generation: u64,
    file: std::fs::File,
    bytes_written: u64,
    estimated_record_bytes: usize,
}

impl RecordJournal {
    fn path_for(record: &Path) -> PathBuf {
        let mut os = record.as_os_str().to_os_string();
        os.push(".journal");
        PathBuf::from(os)
    }

    fn open(record_path: &Path, generation: u64, base_record: &Record) -> Result<Self, String> {
        use std::os::unix::fs::OpenOptionsExt as _;

        let estimated_record_bytes = serde_json::to_string_pretty(base_record).map_err(|e| e.to_string())?.len();
        let path = Self::path_for(record_path);
        if let Some(dir) = path.parent() {
            std::fs::create_dir_all(dir).map_err(|e| format!("{}: {e}", dir.display()))?;
        }
        let file = std::fs::OpenOptions::new()
            .create(true)
            .write(true)
            .truncate(true)
            .custom_flags(libc::O_NOFOLLOW | libc::O_CLOEXEC)
            .open(&path)
            .map_err(|e| format!("{}: {e}", path.display()))?;
        Ok(Self { path, generation, file, bytes_written: 0, estimated_record_bytes })
    }

    fn check_record_budget(&self, record: &Record, before: &Before, body_digest: &str) -> Result<usize, String> {
        const ENTRY_PRETTY_OVERHEAD: usize = 256;
        let committed_before = Before {
            written: Some(body_digest.into()),
            pending_written: None,
            ..before.clone()
        };
        let entry_bytes = serde_json::to_string_pretty(&committed_before)
            .map_err(|e| e.to_string())?
            .len()
            .saturating_add(ENTRY_PRETTY_OVERHEAD);
        let projected = self.estimated_record_bytes.saturating_add(entry_bytes);
        if u64::try_from(projected).unwrap_or(u64::MAX) > MAX_TEXT_FILE_BYTES {
            let projected_before: Vec<Before> = record
                .before
                .iter()
                .map(|entry| {
                    if entry.target == committed_before.target {
                        committed_before.clone()
                    } else {
                        entry.clone()
                    }
                })
                .collect();
            let projected_record = Record {
                tx_id: self.generation,
                families: record.families.clone(),
                before: projected_before,
            };
            let exact = serde_json::to_string_pretty(&projected_record).map_err(|e| e.to_string())?.len();
            if u64::try_from(exact).unwrap_or(u64::MAX) > MAX_TEXT_FILE_BYTES {
                return Err(format!("{}: ownership record exceeds maximum size", self.path.display()));
            }
            return Ok(exact.saturating_sub(self.estimated_record_bytes));
        }
        Ok(entry_bytes)
    }

    fn append(&mut self, op: JournalOp) -> Result<(), String> {
        use std::io::{Seek as _, Write as _};

        let mut line = serde_json::to_string(&JournalLine { generation: self.generation, op }).map_err(|e| e.to_string())?;
        line.push('\n');
        let len = u64::try_from(line.len()).unwrap_or(u64::MAX);
        if self.bytes_written.saturating_add(len) > MAX_TEXT_FILE_BYTES {
            return Err(format!("{}: ownership journal exceeds maximum size", self.path.display()));
        }
        let prev = self.bytes_written;
        if let Err(err) = self.file.write_all(line.as_bytes()) {
            let _ = self.file.set_len(prev);
            let _ = self.file.seek(std::io::SeekFrom::Start(prev));
            return Err(format!("{}: {err}", self.path.display()));
        }
        self.bytes_written = prev + len;
        Ok(())
    }
}

fn replay_journal_text(record: &mut Record, journal_text: &str) -> bool {
    let base_tx = record.tx_id;
    let mut replayed = false;
    for raw in journal_text.split_inclusive('\n') {
        if !raw.ends_with('\n') {
            // Incomplete trailing line from an interrupted write — ignore safely.
            break;
        }
        let Ok(entry) = serde_json::from_str::<JournalLine>(raw.trim_end()) else {
            // Skip a damaged line instead of discarding complete entries after it.
            continue;
        };
        if entry.generation <= base_tx {
            // Already compacted into `font-sync.json`.
            continue;
        }
        replayed = true;
        match entry.op {
            JournalOp::Remember { before } => {
                if !record.before.iter().any(|b| b.target == before.target) {
                    record.before.push(before);
                }
            }
            JournalOp::Written { target, written } => {
                if let Some(b) = record.before.iter_mut().find(|b| b.target == target) {
                    b.written = Some(written);
                    b.pending_written = None;
                }
            }
            JournalOp::Stage { target, pending, landed } => {
                if let Some(b) = record.before.iter_mut().find(|b| b.target == target) {
                    if landed.is_some() {
                        b.written = landed;
                    }
                    b.pending_written = Some(pending);
                }
            }
            JournalOp::Forget { target } => {
                record.before.retain(|b| b.target != target);
            }
        }
    }
    replayed
}

fn load_with_journal(record_path: &Path) -> Result<Option<Record>, String> {
    let base = load(record_path)?;
    let jpath = RecordJournal::path_for(record_path);
    let Some(journal_text) = read_regular_text(&jpath)? else {
        return Ok(base);
    };
    let mut record = base.unwrap_or_default();
    let replayed = replay_journal_text(&mut record, &journal_text);
    Ok(if replayed || !record.before.is_empty() || record.families.is_some() { Some(record) } else { None })
}

fn remove_journal_ok(record_path: &Path) {
    let _ = remove_file_ok(&RecordJournal::path_for(record_path));
}

fn only_headers(text: &str) -> bool {
    text.lines().map(str::trim).all(|l| l.is_empty() || (l.starts_with('[') && l.ends_with(']')))
}

struct IniWrite {
    file: &'static str,
    section: &'static str,
    key: &'static str,
    group: &'static str,
    only_existing: bool,
    value: String,
}

fn ini_target(file: &str, key: &str) -> String {
    format!("{file}::{key}")
}

/// Persist ownership after each successful mutation so a later failure still
/// leaves a restore record for what already landed.
fn checkpoint(env: &ApplyEnv, record: &mut Record) -> Result<(), String> {
    record.tx_id = record.tx_id.saturating_add(1);
    if record.before.is_empty() {
        remove_file_ok(&env.record)?;
    } else {
        save_record(env, record)?;
    }
    remove_journal_ok(&env.record);
    Ok(())
}

fn remove_file_ok(path: &Path) -> Result<(), String> {
    match std::fs::remove_file(path) {
        Ok(()) => Ok(()),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(()),
        Err(e) => Err(format!("{}: {e}", path.display())),
    }
}

fn apply_ini(env: &ApplyEnv, record: &mut Record, report: &mut Report, w: IniWrite) -> Result<(), String> {
    let path = env.config.join(w.file);
    let current = std::fs::read_to_string(&path).ok();
    if current.is_none() && w.only_existing {
        return Ok(());
    }
    let text = current.clone().unwrap_or_default();
    let previous = ini_get(&text, w.section, w.key);
    let target = ini_target(w.file, w.key);
    let already_recorded = record.before.iter().any(|b| b.target == target);
    let needs_write = previous.as_deref() != Some(w.value.as_str());
    remember(record, &target, w.group, previous, current.is_none());
    if needs_write {
        // A new entry, or the value about to land staged as Mandara's
        // (see `stage_in_mem`), is saved before the write.
        if (!already_recorded || stage_in_mem(record, &target, &w.value, |pending| ini_get(&text, w.section, w.key).as_deref() == Some(pending)).is_some())
            && let Err(err) = checkpoint(env, record)
        {
            if !already_recorded {
                record.before.retain(|b| b.target != target);
            }
            return Err(err);
        }
        let next = ini_set(&text, w.section, w.key, Some(&w.value));
        if let Err(err) = write(&path, &next) {
            if !already_recorded {
                record.before.retain(|b| b.target != target);
                let _ = persist_record(env, record);
            }
            return Err(err);
        }
        if !report.changed.iter().any(|c| c == w.file) {
            report.changed.push(w.file.into());
        }
    }
    if let Err(err) = mark_written(env, record, &target, &w.value) {
        if !already_recorded && !needs_write {
            record.before.retain(|b| b.target != target);
        }
        return Err(err);
    }
    Ok(())
}

fn apply_gsettings(env: &ApplyEnv, gs: &dyn FontGsettings, record: &mut Record, report: &mut Report, key: &str, value: &str) -> Result<(), String> {
    let target = format!("gsettings:{key}");
    let previous = match gs.get(key)? {
        GsettingsRead::Value(v) => v,
        GsettingsRead::Unavailable | GsettingsRead::NoSchemas => return Ok(()),
    };
    let already_recorded = record.before.iter().any(|b| b.target == target);
    remember(record, &target, "gtk", Some(previous.clone()), false);
    if already_recorded && previous != value {
        stage_in_mem(record, &target, value, |pending| pending == previous);
    }
    if let Err(err) = checkpoint(env, record) {
        if !already_recorded {
            record.before.retain(|b| b.target != target);
        }
        return Err(err);
    }
    if previous != value {
        if !gs.set(key, value) {
            return Err(format!("gsettings set {GSETTINGS_SCHEMA} {key} failed"));
        }
        report.changed.push(target.clone());
    }
    mark_written(env, record, &target, value)
}

fn flatpak_fontconfig_targets(env: &ApplyEnv, errors: &mut Vec<String>) -> Vec<(String, PathBuf)> {
    let Some(root) = env.flatpak_apps.as_ref() else { return Vec::new() };
    let entries = match std::fs::read_dir(root) {
        Ok(entries) => entries,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Vec::new(),
        Err(e) => {
            errors.push(format!("{}: {e}", root.display()));
            return Vec::new();
        }
    };
    let mut out = Vec::new();
    for entry in entries {
        let entry = match entry {
            Ok(entry) => entry,
            Err(e) => {
                errors.push(format!("{}: {e}", root.display()));
                continue;
            }
        };
        let path = entry.path();
        match std::fs::metadata(&path) {
            Ok(m) if m.is_dir() => {}
            Ok(_) => continue,
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => continue,
            Err(e) => {
                errors.push(format!("{}: {e}", path.display()));
                continue;
            }
        }
        let cfg_dir = path.join("config");
        match std::fs::metadata(&cfg_dir) {
            Ok(m) if m.is_dir() => {}
            Ok(_) => continue,
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => continue,
            Err(e) => {
                errors.push(format!("{}: {e}", cfg_dir.display()));
                continue;
            }
        }
        let Ok(app) = entry.file_name().into_string() else { continue };
        if app.is_empty() || app.starts_with('.') {
            continue;
        }
        out.push((format!("{FLATPAK_PREFIX}{app}"), cfg_dir.join(FONTCONFIG_REL)));
    }
    out.sort_by(|a, b| a.0.cmp(&b.0));
    out
}

fn fontconfig_target_path(env: &ApplyEnv, target: &str) -> Option<PathBuf> {
    if target == FONTCONFIG_REL {
        return Some(env.config.join(FONTCONFIG_REL));
    }
    let app = target.strip_prefix(FLATPAK_PREFIX)?;
    env.flatpak_apps.as_ref().map(|root| root.join(app).join("config").join(FONTCONFIG_REL))
}

const FONTCONFIG_DROPIN_MODE: u32 = 0o644;

fn apply_fontconfig_at(
    env: &ApplyEnv,
    record: &mut Record,
    report: &mut Report,
    mut journal: Option<&mut RecordJournal>,
    target: &str,
    path: &Path,
    body: &str,
    body_digest: &str,
) -> Result<(), String> {
    use std::os::unix::fs::PermissionsExt as _;

    let already_recorded = record.before.iter().any(|b| b.target == target);
    // A drop-in too large to read whole (an older build's) is replaced only
    // when the record already keeps its original; otherwise it is refused
    // unread.
    let (current, large) = match read_plain(path, already_recorded)? {
        None => (None, None),
        Some(Plain::Text(text)) => (Some(text), None),
        Some(Plain::Large { sha256 }) if already_recorded => (None, Some(sha256)),
        Some(Plain::Large { .. }) => return Err(format!("{}: file exceeds maximum size", path.display())),
    };
    let on_disk = current.as_deref().map(Disk::Text).or(large.as_deref().map(Disk::Sha256));
    let needs_write = large.is_some() || current.as_deref() != Some(body);
    let adopted_mandara = current.as_deref().is_some_and(|s| s.contains(FONTCONFIG_MARKER));
    let created = current.is_none() || adopted_mandara;
    let previous = if adopted_mandara { None } else { current.clone() };
    remember(record, target, "fontconfig", previous, created);
    // Stage the incoming body digest on the very first write too so an
    // interruption after `write` leaves version-independent SHA-256 ownership
    // evidence even for older releases that do not know about `fallback`.
    if !already_recorded
        && needs_write
        && let Some(before) = record.before.iter_mut().find(|b| b.target == target)
    {
        before.pending_written = Some(body_digest.into());
    }

    let mut journal_remembered = false;
    if !already_recorded
        && let Some(before) = record.before.iter().find(|b| b.target == target).cloned()
    {
        match journal.as_deref_mut() {
            Some(j) => {
                let delta = match j.check_record_budget(record, &before, body_digest) {
                    Ok(d) => d,
                    Err(err) => {
                        record.before.retain(|b| b.target != target);
                        return Err(err);
                    }
                };
                if let Err(err) = j.append(JournalOp::Remember { before }) {
                    record.before.retain(|b| b.target != target);
                    return Err(err);
                }
                j.estimated_record_bytes = j.estimated_record_bytes.saturating_add(delta);
                journal_remembered = true;
            }
            None if needs_write => {
                let committed_before = Before {
                    written: Some(body_digest.into()),
                    pending_written: None,
                    ..before
                };
                let projected = Record {
                    tx_id: record.tx_id.saturating_add(1),
                    families: record.families.clone(),
                    before: record
                        .before
                        .iter()
                        .map(|entry| {
                            if entry.target == target {
                                committed_before.clone()
                            } else {
                                entry.clone()
                            }
                        })
                        .collect(),
                };
                if let Err(err) = serialize_record_bounded(&env.record, &projected) {
                    record.before.retain(|b| b.target != target);
                    return Err(err);
                }
                if let Err(err) = checkpoint(env, record) {
                    record.before.retain(|b| b.target != target);
                    return Err(err);
                }
            }
            None => {}
        }
    }

    // Owned before it lands: a write interrupted before its record update
    // still restores, the old and the new body both recognised as ours.
    let staged = if already_recorded && needs_write {
        stage_in_mem(record, target, body_digest, |pending| on_disk.is_some_and(|disk| matches_written_fontconfig(Some(pending), disk, None)))
    } else {
        None
    };
    if let Some(promoted) = staged {
        let staged = match journal.as_deref_mut() {
            Some(j) => {
                // The promotion goes with the stage: replayed without a
                // checkpoint, the write found landed is still Mandara's.
                let landed = promoted.then(|| record.before.iter().find(|b| b.target == target).and_then(|b| b.written.clone())).flatten();
                j.append(JournalOp::Stage { target: target.into(), pending: body_digest.into(), landed })
            }
            None => checkpoint(env, record),
        };
        staged?;
    }

    if needs_write {
        if let Err(err) = write(path, body) {
            if !already_recorded {
                record.before.retain(|b| b.target != target);
                match journal.as_deref_mut() {
                    Some(j) if journal_remembered => {
                        let _ = j.append(JournalOp::Forget { target: target.into() });
                    }
                    Some(_) => {}
                    None => {
                        let _ = persist_record(env, record);
                    }
                }
            }
            return Err(err);
        }
        if current.is_none() && large.is_none() {
            let _ = std::fs::set_permissions(path, std::fs::Permissions::from_mode(FONTCONFIG_DROPIN_MODE));
        }
        report.changed.push(target.into());
    }

    if set_written_in_mem(record, target, body_digest) {
        match journal {
            Some(j) => {
                if let Err(err) = j.append(JournalOp::Written { target: target.into(), written: body_digest.into() }) {
                    if !already_recorded && !needs_write {
                        record.before.retain(|b| b.target != target);
                        if journal_remembered {
                            let _ = j.append(JournalOp::Forget { target: target.into() });
                        }
                    }
                    return Err(err);
                }
            }
            None => {
                if let Err(err) = checkpoint(env, record) {
                    if !already_recorded && !needs_write {
                        record.before.retain(|b| b.target != target);
                    }
                    return Err(err);
                }
            }
        }
    }
    Ok(())
}

fn apply_fontconfig(env: &ApplyEnv, record: &mut Record, report: &mut Report, families: &Families, errors: &mut Vec<String>, host_fontconfig_failed: &mut bool) {
    let body = fontconfig_body(families);
    // Never write a drop-in restore couldn't read back whole: such families
    // (a name repeated into megabytes) get no drop-in, host or Flatpak.
    if u64::try_from(body.len()).unwrap_or(u64::MAX) > MAX_TEXT_FILE_BYTES {
        *host_fontconfig_failed = true;
        errors.push(format!("{}: the drop-in for these families would exceed the maximum size", env.config.join(FONTCONFIG_REL).display()));
        return;
    }
    let body_digest = digest_tag(&body);
    if let Err(err) = apply_fontconfig_at(env, record, report, None, FONTCONFIG_REL, &env.config.join(FONTCONFIG_REL), &body, &body_digest) {
        *host_fontconfig_failed = true;
        errors.push(err);
    }
    let flatpaks = flatpak_fontconfig_targets(env, errors);
    if flatpaks.is_empty() {
        return;
    }
    let mut journal = match RecordJournal::open(&env.record, record.tx_id.saturating_add(1), record) {
        Ok(j) => Some(j),
        Err(err) => {
            errors.push(err);
            None
        }
    };
    for (target, path) in flatpaks {
        if let Err(err) = apply_fontconfig_at(env, record, report, journal.as_mut(), &target, &path, &body, &body_digest) {
            errors.push(err);
        }
    }
    drop(journal);
    if let Err(err) = checkpoint(env, record) {
        errors.push(err);
    }
}

fn is_definitely_missing(path: &Path) -> bool {
    matches!(std::fs::symlink_metadata(path), Err(e) if e.kind() == std::io::ErrorKind::NotFound)
}

/// Removes phantom `created: true, written: None` entries left by prior failed
/// writes whose target file is confirmed missing on disk.
fn cleanup_phantom_entries(env: &ApplyEnv, record: &mut Record) -> bool {
    let before_len = record.before.len();
    record.before.retain(|entry| {
        if !(entry.created && entry.written.is_none()) {
            return true;
        }
        if let Some(path) = fontconfig_target_path(env, &entry.target) {
            return !is_definitely_missing(&path);
        }
        if let Some((rel, _, _)) = ini_meta(&entry.target) {
            return !is_definitely_missing(&env.config.join(rel));
        }
        true
    });
    let changed = record.before.len() != before_len;
    if record.before.is_empty() {
        record.families = None;
    }
    changed
}

/// Writes the enabled targets; keeps the first record of what was there.
pub fn apply(families: &Families, targets: Targets, env: &ApplyEnv, gsettings: &dyn FontGsettings) -> Result<Report, String> {
    apply_checked(families, targets, env, gsettings).map_err(|e| e.message)
}

/// Same as [`apply`], surfacing whether the host Fontconfig drop-in itself failed.
pub fn apply_checked(families: &Families, targets: Targets, env: &ApplyEnv, gsettings: &dyn FontGsettings) -> Result<Report, SyncError> {
    apply_checked_until(families, targets, env, gsettings, &|| false)
}

/// Same as [`apply_checked`], but asks `stop` before it starts, once it
/// holds the record lock, before restoring the groups no longer selected
/// and before each target group (fontconfig, GTK, Qt, KDE). Once `stop` says yes, no further group is written: the
/// groups already written stay, each write already in the record, the
/// same state a group that failed leaves, so a later apply or restore
/// picks up from there. A group is never stopped halfway (GTK 3 and 4
/// and gsettings always change together).
pub fn apply_checked_until(families: &Families, targets: Targets, env: &ApplyEnv, gsettings: &dyn FontGsettings, stop: &dyn Fn() -> bool) -> Result<Report, SyncError> {
    if stop() {
        return Ok(Report::default());
    }
    let normalized = families.normalized();
    let families = &normalized;
    let _lock = RecordLock::exclusive(&env.record).map_err(SyncError::other)?;
    // Waiting for the lock (another apply, Studio's follow-up) may have
    // taken long enough for the caller to give up.
    if stop() {
        return Ok(Report::default());
    }
    if !targets.any() {
        return restore_groups_locked(env, gsettings, None);
    }
    let mut record = load_with_journal(&env.record).map_err(SyncError::other)?.unwrap_or_default();
    let _ = cleanup_phantom_entries(env, &mut record);
    let mut report = Report::default();
    // An entry still owned only through the old families keeps them as its
    // own, so a group this apply never reaches (stopped, or failing) stays
    // restorable once `families` moves on.
    pin_ownership(env, &mut record.before, record.families.as_ref(), families);
    // So a mid-apply restore knows which values Mandara meant to own.
    record.families = Some(families.clone());
    checkpoint(env, &mut record).map_err(SyncError::other)?;

    // Drop writes for groups the user turned off.
    let keep = |g: &str| match g {
        "fontconfig" => targets.wants_fontconfig(),
        "gtk" => targets.gtk,
        "qt" => targets.qt,
        "kde" => targets.kde,
        _ => false,
    };
    let off: Vec<String> = record.before.iter().map(|b| b.group.clone()).filter(|g| !keep(g)).collect::<std::collections::BTreeSet<_>>().into_iter().collect();
    if !off.is_empty() {
        // Switched off while this apply got ready: the deselected groups
        // keep their record for a later restore, like the groups below,
        // and nothing changes. A restore that starts runs to its end.
        if stop() {
            return Ok(report);
        }
        match restore_groups_inner(env, gsettings, &mut record, Some(&off)) {
            Ok(partial) => {
                report.changed.extend(partial.changed);
                report.kept.extend(partial.kept);
                // Selective restore may clear `families` when that group held the
                // last entry — re-assert ownership metadata for the targets we keep.
                record.families = Some(families.clone());
                checkpoint(env, &mut record).map_err(SyncError::other)?;
            }
            Err(err) => {
                record.families = Some(families.clone());
                let _ = persist_record(env, &mut record);
                return Err(err);
            }
        }
    }

    let mut errors: Vec<String> = Vec::new();
    let mut host_fontconfig_failed = false;
    if targets.wants_fontconfig() && !stop() {
        apply_fontconfig(env, &mut record, &mut report, families, &mut errors, &mut host_fontconfig_failed);
    }
    if targets.gtk && !stop() {
        for (file, value) in [("gtk-3.0/settings.ini", families.gtk_ui()), ("gtk-4.0/settings.ini", families.gtk_ui())] {
            if let Err(err) = apply_ini(
                env,
                &mut record,
                &mut report,
                IniWrite { file, section: "Settings", key: "gtk-font-name", group: "gtk", only_existing: false, value },
            ) {
                errors.push(err);
            }
        }
        for (key, value) in [
            ("font-name", families.gtk_ui()),
            ("document-font-name", families.gtk_document()),
            ("monospace-font-name", families.gtk_mono()),
        ] {
            if let Err(err) = apply_gsettings(env, gsettings, &mut record, &mut report, key, &value) {
                errors.push(err);
            }
        }
    }
    if targets.qt && !stop() {
        let general = families.qt_font(&families.ui);
        let fixed = families.qt_font(&families.mono);
        for (file, key, value) in [
            ("qt5ct/qt5ct.conf", "general", general.as_str()),
            ("qt5ct/qt5ct.conf", "fixed", fixed.as_str()),
            ("qt6ct/qt6ct.conf", "general", general.as_str()),
            ("qt6ct/qt6ct.conf", "fixed", fixed.as_str()),
        ] {
            if let Err(err) = apply_ini(
                env,
                &mut record,
                &mut report,
                IniWrite { file, section: "Fonts", key, group: "qt", only_existing: true, value: value.into() },
            ) {
                errors.push(err);
            }
        }
    }
    if targets.kde && !stop() {
        let ui = families.kde_font(&families.ui);
        let mono = families.kde_font(&families.mono);
        for (key, value) in [("font", ui.as_str()), ("menuFont", ui.as_str()), ("toolBarFont", ui.as_str()), ("smallestReadableFont", ui.as_str()), ("fixed", mono.as_str())] {
            if let Err(err) = apply_ini(env, &mut record, &mut report, IniWrite { file: "kdeglobals", section: "General", key, group: "kde", only_existing: false, value: value.into() }) {
                errors.push(err);
            }
        }
    }

    finalize_apply(report, errors, host_fontconfig_failed, checkpoint(env, &mut record))
}

fn finalize_apply(
    report: Report,
    mut errors: Vec<String>,
    host_fontconfig_failed: bool,
    checkpoint_res: Result<(), String>,
) -> Result<Report, SyncError> {
    if let Err(err) = checkpoint_res {
        errors.push(err);
    }
    if errors.is_empty() {
        Ok(report)
    } else {
        Err(SyncError { message: errors.join("; "), host_fontconfig_failed })
    }
}

/// Restores every recorded write (master switch off).
pub fn restore(env: &ApplyEnv, gsettings: &dyn FontGsettings) -> Result<Report, String> {
    restore_checked(env, gsettings).map_err(|e| e.message)
}

/// Same as [`restore`], surfacing whether the host Fontconfig drop-in itself failed.
pub fn restore_checked(env: &ApplyEnv, gsettings: &dyn FontGsettings) -> Result<Report, SyncError> {
    let _lock = RecordLock::exclusive(&env.record).map_err(SyncError::other)?;
    restore_groups_locked(env, gsettings, None)
}

fn persist_record(env: &ApplyEnv, record: &mut Record) -> Result<(), String> {
    record.tx_id = record.tx_id.saturating_add(1);
    if record.before.is_empty() {
        remove_file_ok(&env.record)?;
    } else {
        save_record(env, record)?;
    }
    remove_journal_ok(&env.record);
    Ok(())
}

fn restore_groups_locked(env: &ApplyEnv, gsettings: &dyn FontGsettings, only: Option<&[String]>) -> Result<Report, SyncError> {
    let mut record = load_with_journal(&env.record).map_err(SyncError::other)?.unwrap_or_default();
    let cleaned = cleanup_phantom_entries(env, &mut record);
    if record.before.is_empty() {
        if cleaned || !is_definitely_missing(&env.record) {
            let _ = remove_file_ok(&env.record);
            remove_journal_ok(&env.record);
        }
        return Ok(Report::default());
    }
    if cleaned {
        let _ = persist_record(env, &mut record);
    }
    match restore_groups_inner(env, gsettings, &mut record, only) {
        Ok(report) => {
            persist_record(env, &mut record).map_err(SyncError::other)?;
            Ok(report)
        }
        Err(err) => {
            // Keep remaining ownership so a retry can finish the restore.
            let _ = persist_record(env, &mut record);
            Err(err)
        }
    }
}

fn restore_groups_inner(env: &ApplyEnv, gsettings: &dyn FontGsettings, record: &mut Record, only: Option<&[String]>) -> Result<Report, SyncError> {
    let mut report = Report::default();
    let applied = record.families.clone();
    let mut pending = std::mem::take(&mut record.before);
    let mut keep = Vec::new();
    let mut errors: Vec<String> = Vec::new();
    let mut host_fontconfig_failed = false;
    let idx = 0;
    while idx < pending.len() {
        let before = &pending[idx];
        if only.is_some_and(|groups| !groups.iter().any(|g| g == &before.group)) {
            keep.push(pending.remove(idx));
            continue;
        }
        if before.target.starts_with("gsettings:") {
            let key = before.target.trim_start_matches("gsettings:").to_string();
            let target = before.target.clone();
            let previous = before.value.clone();
            let now = match gsettings.get(&key) {
                Ok(GsettingsRead::Value(v)) => v,
                Ok(GsettingsRead::Unavailable) => {
                    // Schema gone — nothing left to restore.
                    pending.remove(idx);
                    continue;
                }
                Ok(GsettingsRead::NoSchemas) => {
                    keep.push(pending.remove(idx));
                    errors.push(mandara_i18n::tf("gsettings finds no schemas, so {key} will be restored later", &[("key", &key)]));
                    continue;
                }
                Err(err) => {
                    keep.push(pending.remove(idx));
                    errors.push(err);
                    continue;
                }
            };
            let mandara = before.written.clone().or_else(|| applied.as_ref().map(|f| expected_gsettings(&key, f).unwrap_or_default()));
            if mandara.as_ref() == Some(&now) || before.pending_written.as_ref() == Some(&now) {
                match previous {
                    Some(ref old) if gsettings.set(&key, old) => {
                        report.changed.push(target);
                        pending.remove(idx);
                    }
                    Some(_) => {
                        keep.push(pending.remove(idx));
                        errors.push(format!("gsettings set {GSETTINGS_SCHEMA} {key} failed during restore"));
                    }
                    None => {
                        report.changed.push(target);
                        pending.remove(idx);
                    }
                }
            } else {
                report.kept.push(target);
                keep.push(pending.remove(idx));
            }
            continue;
        }
        if let Some(path) = fontconfig_target_path(env, &before.target) {
            let is_host_fc = before.target == FONTCONFIG_REL;
            // Like pinning: a plain, bounded file only. A sandboxed app can
            // put a symlink or a pipe at its own drop-in, and this runs under
            // the record lock every other font job waits on. One too large
            // to read (an older build's) is compared by its digest.
            let now = match read_plain(&path, true) {
                Ok(Some(plain)) => plain,
                Ok(None) => {
                    pending.remove(idx);
                    continue;
                }
                Err(e) => {
                    if is_host_fc {
                        host_fontconfig_failed = true;
                    }
                    keep.push(pending.remove(idx));
                    errors.push(e);
                    continue;
                }
            };
            let matches_ours = matches_before_fontconfig(before, now.disk(), applied.as_ref());
            if !matches_ours {
                if !before.created && before.value.as_deref().is_some_and(|old| now.disk().holds(old)) {
                    // Already matches the recorded original (e.g. restored via `fonts-admin`).
                    report.changed.push(before.target.clone());
                    pending.remove(idx);
                    continue;
                }
                report.kept.push(before.target.clone());
                keep.push(pending.remove(idx));
                continue;
            }
            let created = before.created;
            let old = before.value.clone();
            if let Err(err) = (|| -> Result<(), String> {
                if created {
                    remove_file_ok(&path)?;
                    if let Some(dir) = path.parent() {
                        let _ = std::fs::remove_dir(dir);
                    }
                } else if let Some(old) = &old {
                    write(&path, old)?;
                } else {
                    remove_file_ok(&path)?;
                }
                Ok(())
            })() {
                if is_host_fc {
                    host_fontconfig_failed = true;
                }
                keep.push(pending.remove(idx));
                errors.push(err);
                continue;
            }
            report.changed.push(before.target.clone());
            pending.remove(idx);
            continue;
        }
        if before.target == FONTCONFIG_REL || before.target.starts_with(FLATPAK_PREFIX) {
            if before.target == FONTCONFIG_REL {
                host_fontconfig_failed = true;
            }
            let target = before.target.clone();
            keep.push(pending.remove(idx));
            errors.push(format!("Cannot resolve fontconfig restore target: {target}"));
            continue;
        }
        let Some((rel, section, key)) = ini_meta(&before.target) else {
            keep.push(pending.remove(idx));
            continue;
        };
        let path = env.config.join(rel);
        let text = match std::fs::read_to_string(&path) {
            Ok(text) => text,
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => {
                pending.remove(idx);
                continue;
            }
            Err(e) => {
                keep.push(pending.remove(idx));
                errors.push(format!("{}: {e}", path.display()));
                continue;
            }
        };
        let now = ini_get(&text, section, key);
        let expected = before.written.clone().or_else(|| applied.as_ref().and_then(|f| expected_ini(rel, key, f)));
        let staged = now.is_some() && now == before.pending_written;
        if now != expected && !staged {
            report.kept.push(before.target.clone());
            keep.push(pending.remove(idx));
            continue;
        }
        let next = ini_set(&text, section, key, before.value.as_deref());
        let created = before.created;
        if let Err(err) = (|| -> Result<(), String> {
            if created && only_headers(&next) {
                remove_file_ok(&path)?;
                if let Some(dir) = path.parent().filter(|d| *d != env.config) {
                    let _ = std::fs::remove_dir(dir);
                }
            } else {
                write(&path, &next)?;
            }
            Ok(())
        })() {
            keep.push(pending.remove(idx));
            errors.push(err);
            continue;
        }
        if !report.changed.iter().any(|c| c == rel) {
            report.changed.push(rel.into());
        }
        pending.remove(idx);
    }
    record.before = keep;
    if record.before.is_empty() {
        record.families = None;
    }
    if errors.is_empty() {
        Ok(report)
    } else {
        Err(SyncError { message: errors.join("; "), host_fontconfig_failed })
    }
}

fn ini_meta(target: &str) -> Option<(&str, &'static str, &str)> {
    let (file, key) = target.split_once("::")?;
    let section = match (file, key) {
        ("gtk-3.0/settings.ini" | "gtk-4.0/settings.ini", "gtk-font-name") => "Settings",
        ("qt5ct/qt5ct.conf" | "qt6ct/qt6ct.conf", "general" | "fixed") => "Fonts",
        ("kdeglobals", "font" | "menuFont" | "toolBarFont" | "smallestReadableFont" | "fixed") => "General",
        _ => return None,
    };
    Some((file, section, key))
}

/// What Mandara writes to gsettings `key` for `f`.
fn expected_gsettings(key: &str, f: &Families) -> Option<String> {
    match key {
        "font-name" => Some(f.gtk_ui()),
        "document-font-name" => Some(f.gtk_document()),
        "monospace-font-name" => Some(f.gtk_mono()),
        _ => None,
    }
}

/// Gives each entry in `before` with no written value of its own (from an
/// older build, or a write interrupted before it was recorded) the value
/// `old` families put there, before the record's families move to `next`:
/// restore recognises such an entry only through the families, and the
/// group holding it may not run this time (Typography switched off between
/// groups, or the group failing). A Fontconfig body counts only when it is
/// on disk as `old` wrote it, read as every other Fontconfig read here is
/// (a regular file, no symlink followed, size-capped, never waiting on a
/// pipe): the record lock is held, and a Flatpak app writes its own
/// drop-in folder. Nothing changes when the families stay.
fn pin_ownership(env: &ApplyEnv, before: &mut [Before], old: Option<&Families>, next: &Families) {
    let Some(old) = old.filter(|old| *old != next) else { return };
    for entry in before.iter_mut().filter(|b| b.written.is_none()) {
        entry.written = if let Some(key) = entry.target.strip_prefix("gsettings:") {
            expected_gsettings(key, old)
        } else if let Some((rel, _, key)) = ini_meta(&entry.target) {
            expected_ini(rel, key, old)
        } else if let Some(path) = fontconfig_target_path(env, &entry.target) {
            read_plain(&path, true)
                .ok()
                .flatten()
                .filter(|disk| matches_written_fontconfig(None, disk.disk(), Some(old)))
                .map(|disk| disk.disk().tag())
        } else {
            None
        };
    }
}

fn expected_ini(file: &str, key: &str, f: &Families) -> Option<String> {
    match (file, key) {
        ("gtk-3.0/settings.ini" | "gtk-4.0/settings.ini", "gtk-font-name") => Some(f.gtk_ui()),
        ("qt5ct/qt5ct.conf" | "qt6ct/qt6ct.conf", "general") => Some(f.qt_font(&f.ui)),
        ("qt5ct/qt5ct.conf" | "qt6ct/qt6ct.conf", "fixed") => Some(f.qt_font(&f.mono)),
        ("kdeglobals", "fixed") => Some(f.kde_font(&f.mono)),
        ("kdeglobals", "font" | "menuFont" | "toolBarFont" | "smallestReadableFont") => Some(f.kde_font(&f.ui)),
        _ => None,
    }
}

/// Reconcile config → desktop: apply when enabled, restore when not.
pub fn reconcile(cfg: &mandara_config::ShellConfig, env: &ApplyEnv, gsettings: &dyn FontGsettings) -> Result<Report, String> {
    reconcile_checked(cfg, env, gsettings).map_err(|e| e.message)
}

/// Same as [`reconcile`], surfacing whether the host Fontconfig drop-in itself failed.
pub fn reconcile_checked(cfg: &mandara_config::ShellConfig, env: &ApplyEnv, gsettings: &dyn FontGsettings) -> Result<Report, SyncError> {
    reconcile_checked_until(cfg, env, gsettings, &|| false)
}

/// Same as [`reconcile_checked`], asking `stop` the way
/// [`apply_checked_until`] does. A restore (sync switched off) is asked
/// only before it starts: once begun it puts every value back.
pub fn reconcile_checked_until(cfg: &mandara_config::ShellConfig, env: &ApplyEnv, gsettings: &dyn FontGsettings, stop: &dyn Fn() -> bool) -> Result<Report, SyncError> {
    let sync = &cfg.typography.sync;
    if !sync.enabled {
        if stop() {
            return Ok(Report::default());
        }
        return restore_checked(env, gsettings);
    }
    let targets = Targets {
        fontconfig: sync.fontconfig,
        gtk: sync.gtk,
        qt: sync.qt,
        kde: sync.kde,
        browsers: sync.browsers,
    };
    apply_checked_until(&Families::from_typography(&cfg.typography), targets, env, gsettings, stop)
}

/// Whether Mandara currently owns a system-font record.
pub fn active(env: &ApplyEnv) -> bool {
    // Coordinate with any concurrent `apply`/`restore` across threads/processes.
    let _lock = match RecordLock::if_present(&env.record) {
        Ok(lock) => lock,
        Err(_) => return true,
    };
    // An unreadable record may still own writes: report them as active.
    match load_with_journal(&env.record) {
        Ok(Some(mut record)) => {
            let _ = cleanup_phantom_entries(env, &mut record);
            !record.before.is_empty()
        }
        Ok(None) => false,
        Err(_) => true,
    }
}

/// Checks whether the current user can create, overwrite, and remove
/// `~/.config/fontconfig/conf.d/50-mandara-fonts.conf` without elevation.
pub fn fontconfig_access(env: &ApplyEnv) -> FontconfigAccess {
    // SAFETY: `geteuid` is a stateless POSIX query with no preconditions.
    let euid = unsafe { libc::geteuid() };
    fontconfig_access_with(&env.config, euid, |dir| dir_is_writable(dir, euid))
}

fn dir_is_writable(dir: &Path, euid: u32) -> bool {
    if euid == ROOT_UID {
        return true;
    }
    let Ok(c_path) = std::ffi::CString::new(dir.as_os_str().as_encoded_bytes()) else {
        return false;
    };
    // SAFETY: `c_path` is NUL-terminated; `faccessat` checks real/effective permissions without mutating disk.
    unsafe { libc::faccessat(libc::AT_FDCWD, c_path.as_ptr(), libc::W_OK | libc::X_OK, libc::AT_EACCESS) == 0 }
}

fn classify_blocked_owner(path: &Path, uid: u32, is_symlink: bool, reason: &str) -> FontconfigAccess {
    if !is_symlink && uid == ROOT_UID {
        FontconfigAccess::OwnedByRoot { path: path.to_path_buf() }
    } else {
        FontconfigAccess::NotWritable { path: path.to_path_buf(), reason: reason.into() }
    }
}

fn fontconfig_access_with(config_dir: &Path, euid: u32, is_dir_writable: impl Fn(&Path) -> bool) -> FontconfigAccess {
    use std::os::unix::fs::MetadataExt as _;

    let fc_dir = config_dir.join("fontconfig");
    let conf_d = fc_dir.join("conf.d");
    let dropin = conf_d.join("50-mandara-fonts.conf");

    for (path, must_be_dir) in [(config_dir, true), (fc_dir.as_path(), true), (conf_d.as_path(), true), (dropin.as_path(), false)] {
        if let Ok(meta) = std::fs::symlink_metadata(path) {
            if meta.file_type().is_symlink() {
                return FontconfigAccess::NotWritable { path: path.to_path_buf(), reason: "managed via symlink".into() };
            }
            if must_be_dir && !meta.is_dir() {
                return FontconfigAccess::NotWritable { path: path.to_path_buf(), reason: "not a directory".into() };
            }
        }
    }

    if let Ok(dir_meta) = std::fs::symlink_metadata(&conf_d) {
        if !is_dir_writable(&conf_d) {
            return classify_blocked_owner(&conf_d, dir_meta.uid(), false, "permission denied");
        }
        if dir_meta.mode() & STICKY_BIT != 0
            && let Ok(file_meta) = std::fs::symlink_metadata(&dropin)
            && file_meta.uid() != euid
            && euid != ROOT_UID
        {
            return classify_blocked_owner(&dropin, file_meta.uid(), file_meta.file_type().is_symlink(), "permission denied");
        }
        return FontconfigAccess::Writable;
    }

    for dir in [fc_dir.as_path(), config_dir] {
        if let Ok(dir_meta) = std::fs::symlink_metadata(dir) {
            if !is_dir_writable(dir) {
                return classify_blocked_owner(dir, dir_meta.uid(), false, "permission denied");
            }
            return FontconfigAccess::Writable;
        }
    }

    for ancestor in config_dir.ancestors().skip(1) {
        if let Ok(meta) = std::fs::symlink_metadata(ancestor) {
            if meta.file_type().is_symlink() || !meta.is_dir() {
                return FontconfigAccess::NotWritable { path: ancestor.to_path_buf(), reason: "not a writable directory".into() };
            }
            if !is_dir_writable(ancestor) {
                return classify_blocked_owner(ancestor, meta.uid(), false, "permission denied");
            }
            return FontconfigAccess::Writable;
        }
    }

    FontconfigAccess::NotWritable { path: config_dir.to_path_buf(), reason: "missing parent directory".into() }
}

/// Resolves relative path components from `home` to `target` if `target` (or its
/// deepest existing ancestor) canonicalizes inside `home`, matching `fonts-admin`.
fn resolve_home_relative_components(home: &Path, target: &Path) -> Result<Vec<std::ffi::OsString>, String> {
    if !target.is_absolute()
        || target.components().any(|c| matches!(c, std::path::Component::ParentDir | std::path::Component::CurDir))
    {
        return Err(format!("invalid config directory: {}", target.display()));
    }
    let canon_home = std::fs::canonicalize(home).map_err(|e| format!("{}: {e}", home.display()))?;
    let existing = target
        .ancestors()
        .find(|a| a.exists())
        .ok_or_else(|| format!("missing ancestor for {}", target.display()))?;
    let canon_existing = std::fs::canonicalize(existing).map_err(|e| format!("{}: {e}", existing.display()))?;
    let existing_rel = canon_existing
        .strip_prefix(&canon_home)
        .map_err(|_| format!("{} is outside {}'s home directory", target.display(), home.display()))?;
    let tail_rel = target
        .strip_prefix(existing)
        .map_err(|_| format!("invalid config directory: {}", target.display()))?;
    let mut parts = Vec::new();
    for comp in existing_rel.components().chain(tail_rel.components()) {
        match comp {
            std::path::Component::Normal(s) => parts.push(s.to_os_string()),
            _ => return Err(format!("invalid path component in {}", target.display())),
        }
    }
    Ok(parts)
}

/// Returns `true` when `env.config` sits within the user's home directory and
/// passes the same boundary enforced by `mandara fonts-admin`.
pub fn config_dir_in_home(env: &ApplyEnv) -> bool {
    let Some(home) = dirs::home_dir() else { return false };
    resolve_home_relative_components(&home, &env.config).is_ok()
}

fn recorded_fontconfig_ownership(rec: Option<&Record>, on_disk: Option<&str>) -> Option<bool> {
    let rec = rec?;
    let before = rec.before.iter().find(|b| b.target == FONTCONFIG_REL)?;
    Some(match on_disk {
        Some(disk) => matches_before_fontconfig(before, Disk::Text(disk), rec.families.as_ref()),
        None => true,
    })
}

/// Diagnoses whether `fontconfig` needs manual/elevated intervention under `cfg`.
pub fn fontconfig_action_needed(cfg: &mandara_config::ShellConfig, env: &ApplyEnv) -> Option<FontconfigNotice> {
    let access = fontconfig_access(env);
    if access == FontconfigAccess::Writable {
        return None;
    }
    let sync = &cfg.typography.sync;
    let wants_fc = sync.enabled && (sync.fontconfig || sync.browsers);
    let path = env.config.join(FONTCONFIG_REL);
    let _lock = RecordLock::if_present(&env.record).ok().flatten();
    let on_disk = read_regular_text(&path);
    let on_disk_missing = matches!(&on_disk, Ok(None));
    let on_disk_text = on_disk.ok().flatten();
    let rec = load_with_journal(&env.record).ok().flatten();

    if wants_fc {
        let desired = fontconfig_body(&Families::from_typography(&cfg.typography));
        if on_disk_text.as_deref() == Some(desired.as_str()) {
            return None;
        }
        let recorded_owner = recorded_fontconfig_ownership(rec.as_ref(), on_disk_text.as_deref());
        let untracked_custom = recorded_owner.is_none() && on_disk_text.as_deref().is_some_and(|text| !text.contains(FONTCONFIG_MARKER));
        if recorded_owner == Some(false) || untracked_custom {
            return Some(FontconfigNotice { access: FontconfigAccess::PreservedCustom { path }, need: FontconfigNeed::Apply });
        }
        return Some(FontconfigNotice { access, need: FontconfigNeed::Apply });
    }

    if on_disk_missing {
        return None;
    }
    let managed_on_disk = match recorded_fontconfig_ownership(rec.as_ref(), on_disk_text.as_deref()) {
        Some(matches) => matches,
        None => on_disk_text.as_deref().is_some_and(|text| text.contains(FONTCONFIG_MARKER)),
    };
    managed_on_disk.then_some(FontconfigNotice { access, need: FontconfigNeed::Restore })
}

mod fd_at {
    use super::*;
    use std::ffi::CString;

    pub fn cstr_component(name: &std::ffi::OsStr) -> Result<CString, String> {
        let bytes = name.as_encoded_bytes();
        if bytes.is_empty() || bytes.contains(&b'/') || bytes == b"." || bytes == b".." {
            return Err("invalid path component".into());
        }
        CString::new(bytes).map_err(|_| "NUL byte in path component".to_string())
    }

    pub fn cstr_path(path: &Path) -> Result<CString, String> {
        CString::new(path.as_os_str().as_encoded_bytes()).map_err(|_| format!("{}: invalid path", path.display()))
    }

    pub fn fstat(fd: &OwnedFd, label: &Path) -> Result<libc::stat, String> {
        let mut st = std::mem::MaybeUninit::<libc::stat>::uninit();
        // SAFETY: `fd` is a valid open descriptor and `st` points to writable `stat` storage.
        if unsafe { libc::fstat(fd.as_raw_fd(), st.as_mut_ptr()) } != 0 {
            return Err(format!("{}: {}", label.display(), std::io::Error::last_os_error()));
        }
        // SAFETY: `fstat` succeeded and initialized `st`.
        Ok(unsafe { st.assume_init() })
    }

    pub fn is_dir(st: &libc::stat) -> bool {
        (st.st_mode & libc::S_IFMT) == libc::S_IFDIR
    }

    pub fn is_reg(st: &libc::stat) -> bool {
        (st.st_mode & libc::S_IFMT) == libc::S_IFREG
    }

    pub fn open_dir_root(path: &Path) -> Result<OwnedFd, String> {
        let c = cstr_path(path)?;
        // SAFETY: `c` is NUL-terminated; `O_NOFOLLOW | O_DIRECTORY | O_CLOEXEC` rejects symlinks and non-dirs atomically.
        let fd = unsafe { libc::open(c.as_ptr(), libc::O_RDONLY | libc::O_DIRECTORY | libc::O_NOFOLLOW | libc::O_CLOEXEC) };
        if fd < 0 {
            return Err(format!("{}: {}", path.display(), std::io::Error::last_os_error()));
        }
        // SAFETY: `fd` is a newly opened descriptor owned solely here.
        Ok(unsafe { OwnedFd::from_raw_fd(fd) })
    }

    pub fn open_at(dir: &OwnedFd, name: &std::ffi::OsStr, flags: libc::c_int, mode: u32) -> std::io::Result<OwnedFd> {
        let c = cstr_component(name).map_err(std::io::Error::other)?;
        // SAFETY: `dir` is a valid directory fd, `c` is NUL-terminated, `mode` promoted as `c_uint` for variadic C ABI.
        let fd = unsafe { libc::openat(dir.as_raw_fd(), c.as_ptr(), flags | libc::O_NOFOLLOW | libc::O_CLOEXEC, mode as libc::c_uint) };
        if fd < 0 {
            return Err(std::io::Error::last_os_error());
        }
        // SAFETY: `fd` is a newly opened descriptor owned solely here.
        Ok(unsafe { OwnedFd::from_raw_fd(fd) })
    }

    pub fn mkdir_at(dir: &OwnedFd, name: &std::ffi::OsStr, mode: u32) -> std::io::Result<()> {
        let c = cstr_component(name).map_err(std::io::Error::other)?;
        // SAFETY: `dir` is a valid directory fd and `c` is NUL-terminated.
        if unsafe { libc::mkdirat(dir.as_raw_fd(), c.as_ptr(), mode as libc::mode_t) } == 0 {
            Ok(())
        } else {
            Err(std::io::Error::last_os_error())
        }
    }

    pub fn fchown(fd: &OwnedFd, uid: u32, gid: u32) -> std::io::Result<()> {
        // SAFETY: `fd` is a valid open descriptor.
        if unsafe { libc::fchown(fd.as_raw_fd(), uid as libc::uid_t, gid as libc::gid_t) } == 0 {
            Ok(())
        } else {
            Err(std::io::Error::last_os_error())
        }
    }

    pub fn fchmod(fd: &OwnedFd, mode: u32) -> std::io::Result<()> {
        // SAFETY: `fd` is a valid open descriptor.
        if unsafe { libc::fchmod(fd.as_raw_fd(), mode as libc::mode_t) } == 0 {
            Ok(())
        } else {
            Err(std::io::Error::last_os_error())
        }
    }

    pub fn rename_at(dir: &OwnedFd, old_name: &std::ffi::OsStr, new_name: &std::ffi::OsStr) -> std::io::Result<()> {
        let old_c = cstr_component(old_name).map_err(std::io::Error::other)?;
        let new_c = cstr_component(new_name).map_err(std::io::Error::other)?;
        // SAFETY: `dir` is valid and both C strings are NUL-terminated.
        if unsafe { libc::renameat(dir.as_raw_fd(), old_c.as_ptr(), dir.as_raw_fd(), new_c.as_ptr()) } == 0 {
            Ok(())
        } else {
            Err(std::io::Error::last_os_error())
        }
    }

    pub fn unlink_at(dir: &OwnedFd, name: &std::ffi::OsStr, flags: libc::c_int) -> std::io::Result<()> {
        let c = cstr_component(name).map_err(std::io::Error::other)?;
        // SAFETY: `dir` is valid and `c` is NUL-terminated.
        if unsafe { libc::unlinkat(dir.as_raw_fd(), c.as_ptr(), flags) } == 0 {
            Ok(())
        } else {
            Err(std::io::Error::last_os_error())
        }
    }
}

/// Root-side administrator helper (`mandara fonts-admin …`) for writing or
/// removing `~/.config/fontconfig/conf.d/50-mandara-fonts.conf` when
/// `~/.config/fontconfig` (or `conf.d`) is owned by `root`, without touching
/// the user's `fonts.conf`.
pub mod admin {
    use super::*;
    use std::ffi::{OsStr, OsString};
    use std::io::{Read as _, Write as _};

    pub const EXIT_OK: i32 = 0;
    pub const EXIT_FAILED: i32 = 1;
    pub const EXIT_USAGE: i32 = 2;
    pub const EXIT_NOT_ROOT: i32 = 3;

    const MAX_FAMILY_LEN: usize = 256;
    const NSS_PASSWD_BUF: usize = 16 * 1024;
    const DIR_MODE: u32 = 0o755;
    const FILE_MODE: u32 = 0o644;
    const DROPIN_NAME: &str = "50-mandara-fonts.conf";

    #[derive(Clone, Debug, PartialEq, Eq)]
    pub enum Action {
        Apply { families: Families, config_dir: Option<PathBuf> },
        Restore { config_dir: Option<PathBuf> },
    }

    impl Action {
        pub const USAGE: &str = "usage: mandara fonts-admin apply --ui <UI> --display <DISPLAY> --arabic <ARABIC> --mono <MONO> [--fallback <FAMILY>]... [--config-dir <DIR>] | restore [--config-dir <DIR>]";

        pub fn parse(args: &[String]) -> Result<Self, String> {
            let Some((sub, rest)) = args.split_first() else {
                return Err(Self::USAGE.into());
            };
            match sub.as_str() {
                "apply" => {
                    let (mut ui, mut display, mut arabic, mut mono, mut config_dir) = (None, None, Some(String::new()), None, None);
                    let mut fallback: Vec<String> = Vec::new();
                    let mut i = 0;
                    while i < rest.len() {
                        let flag = rest[i].as_str();
                        let val = rest.get(i + 1).ok_or_else(|| Self::USAGE.to_string())?;
                        match flag {
                            "--ui" => ui = Some(validate_family(val, false)?),
                            "--display" => display = Some(validate_family(val, false)?),
                            "--arabic" => arabic = Some(validate_family(val, true)?),
                            "--mono" => mono = Some(validate_family(val, false)?),
                            "--fallback" => fallback.push(validate_family(val, false)?),
                            "--config-dir" => config_dir = Some(validate_config_arg(val)?),
                            _ => return Err(Self::USAGE.into()),
                        }
                        i += 2;
                    }
                    Ok(Self::Apply {
                        families: Families {
                            ui: ui.ok_or_else(|| Self::USAGE.to_string())?,
                            display: display.ok_or_else(|| Self::USAGE.to_string())?,
                            arabic: arabic.unwrap_or_default(),
                            mono: mono.ok_or_else(|| Self::USAGE.to_string())?,
                            fallback: normalize_fallbacks(&fallback),
                        },
                        config_dir,
                    })
                }
                "restore" => {
                    let config_dir = match rest {
                        [] => None,
                        [flag, val] if flag == "--config-dir" => Some(validate_config_arg(val)?),
                        _ => return Err(Self::USAGE.into()),
                    };
                    Ok(Self::Restore { config_dir })
                }
                _ => Err(Self::USAGE.into()),
            }
        }
    }

    fn validate_family(value: &str, allow_empty: bool) -> Result<String, String> {
        let trimmed = value.trim();
        if !allow_empty && trimmed.is_empty() {
            return Err("font family cannot be empty".into());
        }
        if trimmed.len() > MAX_FAMILY_LEN || trimmed.chars().any(char::is_control) {
            return Err("invalid font family name".into());
        }
        Ok(trimmed.to_string())
    }

    fn validate_config_arg(raw: &str) -> Result<PathBuf, String> {
        let p = PathBuf::from(raw);
        if !p.is_absolute()
            || p.components()
                .any(|c| matches!(c, std::path::Component::ParentDir | std::path::Component::CurDir))
        {
            return Err(format!("config-dir must be a clean absolute path: {raw}"));
        }
        Ok(p)
    }

    #[derive(Clone, Debug)]
    pub struct Invoker {
        pub uid: u32,
        pub gid: u32,
        pub home: PathBuf,
    }

    fn resolve_invoker() -> Result<Invoker, String> {
        let uid: u32 = ["PKEXEC_UID", "SUDO_UID"]
            .iter()
            .find_map(|var| std::env::var(var).ok()?.parse().ok())
            .ok_or_else(|| "cannot determine invoking user (PKEXEC_UID/SUDO_UID missing)".to_string())?;
        if uid == ROOT_UID {
            return Err("refusing to modify root's fontconfig".into());
        }
        passwd_by_uid(uid)
    }

    fn passwd_by_uid(uid: u32) -> Result<Invoker, String> {
        let mut buf = vec![0u8; NSS_PASSWD_BUF];
        let mut pw = std::mem::MaybeUninit::<libc::passwd>::uninit();
        let mut result: *mut libc::passwd = std::ptr::null_mut();
        // SAFETY: `buf` and `pw` are valid and live across `getpwuid_r`; `result` is checked before deref.
        let rc = unsafe { libc::getpwuid_r(uid, pw.as_mut_ptr(), buf.as_mut_ptr().cast::<libc::c_char>(), buf.len(), &mut result) };
        if rc != 0 || result.is_null() {
            return Err(format!("passwd lookup failed for uid {uid}"));
        }
        // SAFETY: `result` is non-null and points to initialized `pw` referencing `buf`.
        let entry = unsafe { &*result };
        if entry.pw_dir.is_null() {
            return Err(format!("uid {uid} has no home directory"));
        }
        // SAFETY: `pw_dir` is a NUL-terminated C string inside `buf`.
        let home_cstr = unsafe { std::ffi::CStr::from_ptr(entry.pw_dir) };
        let home = PathBuf::from(home_cstr.to_string_lossy().into_owned());
        Ok(Invoker { uid: entry.pw_uid, gid: entry.pw_gid, home })
    }

    struct TempUnlinkGuard<'a> {
        dir: &'a OwnedFd,
        name: OsString,
        armed: bool,
    }

    impl Drop for TempUnlinkGuard<'_> {
        fn drop(&mut self) {
            if self.armed {
                let _ = fd_at::unlink_at(self.dir, &self.name, 0);
            }
        }
    }

    fn verify_owner(st: &libc::stat, invoker_uid: u32, label: &Path) -> Result<(), String> {
        if st.st_uid != invoker_uid && st.st_uid != ROOT_UID {
            return Err(format!("{} belongs to unexpected uid {}", label.display(), st.st_uid));
        }
        Ok(())
    }

    fn map_open_at_err(err: std::io::Error, label: &Path, expect_dir: bool) -> String {
        if err.raw_os_error() == Some(libc::ELOOP) {
            return format!("refusing to follow symlink {}", label.display());
        }
        if expect_dir && err.raw_os_error() == Some(libc::ENOTDIR) {
            return format!("{} exists and is not a directory", label.display());
        }
        format!("{}: {err}", label.display())
    }

    /// Opens an existing directory strictly relative to `parent_fd` (`O_NOFOLLOW | O_DIRECTORY`)
    /// and validates ownership; returns `Ok(None)` on `ENOENT`.
    fn open_dir_pinned(parent_fd: &OwnedFd, name: &OsStr, label: &Path, invoker_uid: u32) -> Result<Option<(OwnedFd, libc::stat)>, String> {
        match fd_at::open_at(parent_fd, name, libc::O_RDONLY | libc::O_DIRECTORY, 0) {
            Ok(fd) => {
                let st = fd_at::fstat(&fd, label)?;
                if !fd_at::is_dir(&st) {
                    return Err(format!("{} exists and is not a directory", label.display()));
                }
                verify_owner(&st, invoker_uid, label)?;
                Ok(Some((fd, st)))
            }
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(None),
            Err(e) => Err(map_open_at_err(e, label, true)),
        }
    }

    /// Opens or creates a directory strictly relative to `parent_fd`, pinning the
    /// resulting descriptor (`O_NOFOLLOW | O_DIRECTORY`) before `fchmod`/`fchown`.
    fn ensure_dir_pinned(parent_fd: &OwnedFd, name: &OsStr, label: &Path, invoker: &Invoker) -> Result<(OwnedFd, libc::stat), String> {
        if let Some(found) = open_dir_pinned(parent_fd, name, label, invoker.uid)? {
            return Ok(found);
        }
        match fd_at::mkdir_at(parent_fd, name, DIR_MODE) {
            Ok(()) => {
                let Some((fd, st)) = open_dir_pinned(parent_fd, name, label, invoker.uid)? else {
                    return Err(format!("{}: vanished after creation", label.display()));
                };
                if let Err(e) = fd_at::fchmod(&fd, DIR_MODE).and_then(|()| fd_at::fchown(&fd, invoker.uid, invoker.gid)) {
                    let _ = fd_at::unlink_at(parent_fd, name, libc::AT_REMOVEDIR);
                    return Err(format!("chown {}: {e}", label.display()));
                }
                let _ = st;
                let st = fd_at::fstat(&fd, label)?;
                Ok((fd, st))
            }
            Err(e) if e.kind() == std::io::ErrorKind::AlreadyExists => {
                open_dir_pinned(parent_fd, name, label, invoker.uid)?
                    .ok_or_else(|| format!("{}: vanished while opening", label.display()))
            }
            Err(e) => Err(format!("{}: {e}", label.display())),
        }
    }

    /// Opens an existing regular file strictly relative to `parent_fd` (`O_NOFOLLOW`)
    /// and validates type/ownership; returns `Ok(None)` on `ENOENT`.
    fn read_file_pinned(parent_fd: &OwnedFd, name: &OsStr, label: &Path, invoker_uid: u32) -> Result<Option<String>, String> {
        let fd = match fd_at::open_at(parent_fd, name, libc::O_RDONLY | libc::O_NONBLOCK, 0) {
            Ok(fd) => fd,
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(None),
            Err(e) => return Err(map_open_at_err(e, label, false)),
        };
        let st = fd_at::fstat(&fd, label)?;
        if !fd_at::is_reg(&st) {
            return Err(format!("{} exists and is not a regular file", label.display()));
        }
        verify_owner(&st, invoker_uid, label)?;
        if u64::try_from(st.st_size).ok().is_some_and(|len| len > MAX_TEXT_FILE_BYTES) {
            return Err(format!("{}: file exceeds maximum size", label.display()));
        }
        let mut text = String::new();
        std::fs::File::from(fd)
            .take(MAX_TEXT_FILE_BYTES + 1)
            .read_to_string(&mut text)
            .map_err(|e| format!("{}: {e}", label.display()))?;
        Ok(Some(text))
    }

    /// [`read_file_pinned`] for the Fontconfig drop-in, which may be larger
    /// than the text cap: such a file comes back as its digest
    /// ([`super::read_plain`]).
    fn read_plain_pinned(parent_fd: &OwnedFd, name: &OsStr, label: &Path, invoker_uid: u32, digest: bool) -> Result<Option<Plain>, String> {
        let fd = match fd_at::open_at(parent_fd, name, libc::O_RDONLY | libc::O_NONBLOCK, 0) {
            Ok(fd) => fd,
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(None),
            Err(e) => return Err(map_open_at_err(e, label, false)),
        };
        let st = fd_at::fstat(&fd, label)?;
        if !fd_at::is_reg(&st) {
            return Err(format!("{} exists and is not a regular file", label.display()));
        }
        verify_owner(&st, invoker_uid, label)?;
        plain_from(std::fs::File::from(fd), u64::try_from(st.st_size).unwrap_or(0), label, digest).map(Some)
    }

    fn resolve_pinned_cfg_dir(invoker: &Invoker, requested: Option<&Path>, create: bool) -> Result<Option<(PathBuf, OwnedFd)>, String> {
        let canon_home = std::fs::canonicalize(&invoker.home).map_err(|e| format!("{}: {e}", invoker.home.display()))?;
        let target = match requested {
            Some(p) => p.to_path_buf(),
            None => canon_home.join(".config"),
        };
        let rel = resolve_home_relative_components(&invoker.home, &target)?;
        let home_fd = fd_at::open_dir_root(&canon_home)?;
        let home_st = fd_at::fstat(&home_fd, &canon_home)?;
        verify_owner(&home_st, invoker.uid, &canon_home)?;

        let mut cur_fd = home_fd;
        let mut cur_path = canon_home;
        for seg in rel {
            cur_path.push(&seg);
            if create {
                let (next_fd, _) = ensure_dir_pinned(&cur_fd, &seg, &cur_path, invoker)?;
                cur_fd = next_fd;
            } else {
                let Some((next_fd, _)) = open_dir_pinned(&cur_fd, &seg, &cur_path, invoker.uid)? else {
                    return Ok(None);
                };
                cur_fd = next_fd;
            }
        }
        Ok(Some((cur_path, cur_fd)))
    }

    fn open_pinned_generated_dir(cfg_fd: &OwnedFd, cfg_path: &Path, invoker_uid: u32) -> Result<Option<(PathBuf, OwnedFd, libc::stat)>, String> {
        let mandara_path = cfg_path.join("mandara");
        let Some((mandara_fd, _)) = open_dir_pinned(cfg_fd, OsStr::new("mandara"), &mandara_path, invoker_uid)? else {
            return Ok(None);
        };
        let gen_path = mandara_path.join("generated");
        let Some((gen_fd, gen_st)) = open_dir_pinned(&mandara_fd, OsStr::new("generated"), &gen_path, invoker_uid)? else {
            return Ok(None);
        };
        Ok(Some((gen_path, gen_fd, gen_st)))
    }

    fn ensure_pinned_generated_dir(cfg_fd: &OwnedFd, cfg_path: &Path, invoker: &Invoker) -> Result<(PathBuf, OwnedFd, libc::stat), String> {
        let mandara_path = cfg_path.join("mandara");
        let (mandara_fd, _) = ensure_dir_pinned(cfg_fd, OsStr::new("mandara"), &mandara_path, invoker)?;
        let gen_path = mandara_path.join("generated");
        let (gen_fd, gen_st) = ensure_dir_pinned(&mandara_fd, OsStr::new("generated"), &gen_path, invoker)?;
        Ok((gen_path, gen_fd, gen_st))
    }

    fn acquire_pinned_record_lock(gen_fd: &OwnedFd, gen_path: &Path, invoker: &Invoker, create: bool) -> Result<Option<RecordLock>, String> {
        let lock_name = OsStr::new("font-sync.json.lock");
        let lock_path = gen_path.join(lock_name);
        let fd = if create {
            let fd = fd_at::open_at(gen_fd, lock_name, libc::O_RDWR | libc::O_CREAT | libc::O_NONBLOCK, FILE_MODE)
                .map_err(|e| map_open_at_err(e, &lock_path, false))?;
            let st = fd_at::fstat(&fd, &lock_path)?;
            if !fd_at::is_reg(&st) {
                return Err(format!("{} exists and is not a regular file", lock_path.display()));
            }
            verify_owner(&st, invoker.uid, &lock_path)?;
            // SAFETY: `geteuid` is a stateless POSIX query with no preconditions.
            if st.st_uid != invoker.uid && unsafe { libc::geteuid() } == ROOT_UID {
                fd_at::fchown(&fd, invoker.uid, invoker.gid)
                    .map_err(|e| format!("chown {}: {e}", lock_path.display()))?;
            }
            fd
        } else {
            match fd_at::open_at(gen_fd, lock_name, libc::O_RDWR | libc::O_NONBLOCK, 0) {
                Ok(fd) => fd,
                Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(None),
                Err(_) => match fd_at::open_at(gen_fd, lock_name, libc::O_RDONLY | libc::O_NONBLOCK, 0) {
                    Ok(fd) => fd,
                    Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(None),
                    Err(e) => return Err(map_open_at_err(e, &lock_path, false)),
                },
            }
        };
        let st = fd_at::fstat(&fd, &lock_path)?;
        if !fd_at::is_reg(&st) {
            return Err(format!("{} exists and is not a regular file", lock_path.display()));
        }
        verify_owner(&st, invoker.uid, &lock_path)?;
        RecordLock::acquire_file(std::fs::File::from(fd), &lock_path).map(Some)
    }

    fn read_pinned_record_in_gen(gen_fd: &OwnedFd, gen_path: &Path, invoker_uid: u32) -> Result<Option<Record>, String> {
        let rec_path = gen_path.join(RECORD_FILE);
        let base = match read_file_pinned(gen_fd, OsStr::new(RECORD_FILE), &rec_path, invoker_uid)? {
            Some(text) => Some(serde_json::from_str::<Record>(&text).map_err(|e| format!("{}: {e}", rec_path.display()))?),
            None => None,
        };
        let journal_name = OsString::from(format!("{RECORD_FILE}.journal"));
        let jpath = gen_path.join(&journal_name);
        let Some(journal_text) = read_file_pinned(gen_fd, &journal_name, &jpath, invoker_uid)? else {
            return Ok(base);
        };
        let mut record = base.unwrap_or_default();
        let replayed = replay_journal_text(&mut record, &journal_text);
        Ok(if replayed || !record.before.is_empty() || record.families.is_some() { Some(record) } else { None })
    }

    fn write_pinned_bytes(dir_fd: &OwnedFd, dir_path: &Path, file_name: &OsStr, chown_to: Option<&Invoker>, bytes: &[u8]) -> Result<(), String> {
        let tmp_name = OsString::from(format!(".{}.{}.tmp", file_name.to_string_lossy(), std::process::id()));
        let tmp_path = dir_path.join(&tmp_name);
        let _ = fd_at::unlink_at(dir_fd, &tmp_name, 0);
        let tmp_fd = fd_at::open_at(dir_fd, &tmp_name, libc::O_WRONLY | libc::O_CREAT | libc::O_EXCL, FILE_MODE)
            .map_err(|e| format!("{}: {e}", tmp_path.display()))?;
        let mut guard = TempUnlinkGuard { dir: dir_fd, name: tmp_name.clone(), armed: true };
        let mut file = std::fs::File::from(tmp_fd);
        file.write_all(bytes).map_err(|e| format!("{}: {e}", tmp_path.display()))?;
        let file_fd = unsafe { std::os::fd::BorrowedFd::borrow_raw(file.as_raw_fd()) };
        if unsafe { libc::fchmod(file_fd.as_raw_fd(), FILE_MODE as libc::mode_t) } != 0 {
            return Err(format!("{}: {}", tmp_path.display(), std::io::Error::last_os_error()));
        }
        if let Some(invoker) = chown_to
            && unsafe { libc::fchown(file_fd.as_raw_fd(), invoker.uid as libc::uid_t, invoker.gid as libc::gid_t) } != 0
        {
            return Err(format!("chown {}: {}", tmp_path.display(), std::io::Error::last_os_error()));
        }
        file.sync_all().map_err(|e| format!("{}: {e}", tmp_path.display()))?;
        drop(file);
        let dest_path = dir_path.join(file_name);
        fd_at::rename_at(dir_fd, &tmp_name, file_name)
            .map_err(|e| format!("{}: {e}", dest_path.display()))?;
        guard.armed = false;
        Ok(())
    }

    fn write_file_pinned(conf_d_fd: &OwnedFd, conf_d_path: &Path, conf_d_owner: u32, invoker: &Invoker, bytes: &[u8]) -> Result<(), String> {
        let chown_to = (conf_d_owner == invoker.uid).then_some(invoker);
        write_pinned_bytes(conf_d_fd, conf_d_path, OsStr::new(DROPIN_NAME), chown_to, bytes)
    }

    fn unlink_pinned_ok(dir_fd: &OwnedFd, dir_path: &Path, name: &OsStr) -> Result<(), String> {
        match fd_at::unlink_at(dir_fd, name, 0) {
            Ok(()) => Ok(()),
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(()),
            Err(e) => Err(format!("{}: {e}", dir_path.join(name).display())),
        }
    }

    fn write_pinned_record(gen_fd: &OwnedFd, gen_path: &Path, gen_owner: u32, invoker: &Invoker, record: &mut Record) -> Result<(), String> {
        record.tx_id = record.tx_id.saturating_add(1);
        let journal_name = OsString::from(format!("{RECORD_FILE}.journal"));
        if record.before.is_empty() {
            unlink_pinned_ok(gen_fd, gen_path, OsStr::new(RECORD_FILE))?;
            unlink_pinned_ok(gen_fd, gen_path, &journal_name)?;
            return Ok(());
        }
        let rec_path = gen_path.join(RECORD_FILE);
        let text = serialize_record_bounded(&rec_path, record)?;
        // SAFETY: `geteuid` is a stateless POSIX query with no preconditions.
        let chown_to = (gen_owner == invoker.uid || unsafe { libc::geteuid() } == ROOT_UID).then_some(invoker);
        write_pinned_bytes(gen_fd, gen_path, OsStr::new(RECORD_FILE), chown_to, text.as_bytes())?;
        let _ = unlink_pinned_ok(gen_fd, gen_path, &journal_name);
        Ok(())
    }

    pub(super) fn stage_fontconfig_before(pre_rec: &mut Record, existing: Option<Disk<'_>>, new_digest: &str) {
        if let Some(before) = pre_rec.before.iter_mut().find(|b| b.target == FONTCONFIG_REL) {
            if let Some(pending) = before.pending_written.take()
                && existing.is_some_and(|disk| matches_written_fontconfig(Some(pending.as_str()), disk, pre_rec.families.as_ref()))
                && before.written.as_deref() != Some(pending.as_str())
            {
                before.written = Some(pending);
            }
            before.pending_written = Some(new_digest.to_string());
        } else {
            pre_rec.before.push(Before {
                target: FONTCONFIG_REL.into(),
                group: "fontconfig".into(),
                value: None,
                created: true,
                written: existing.map(Disk::tag),
                pending_written: Some(new_digest.to_string()),
            });
        }
    }

    pub fn apply_for_invoker(invoker: &Invoker, config_dir: Option<&Path>, families: &Families) -> Result<(), String> {
        let normalized = families.normalized();
        let families = &normalized;
        let (cfg_path, cfg_fd) = resolve_pinned_cfg_dir(invoker, config_dir, true)?
            .ok_or_else(|| "missing config directory".to_string())?;
        let (gen_path, gen_fd, gen_st) = ensure_pinned_generated_dir(&cfg_fd, &cfg_path, invoker)?;
        let _rec_lock = acquire_pinned_record_lock(&gen_fd, &gen_path, invoker, true)?;

        let fc_path = cfg_path.join("fontconfig");
        let (fc_fd, _) = ensure_dir_pinned(&cfg_fd, OsStr::new("fontconfig"), &fc_path, invoker)?;
        let conf_d_path = fc_path.join("conf.d");
        let (conf_d_fd, conf_d_st) = ensure_dir_pinned(&fc_fd, OsStr::new("conf.d"), &conf_d_path, invoker)?;
        let dropin_path = conf_d_path.join(DROPIN_NAME);

        let body = fontconfig_body(families);
        // Never write a drop-in a later restore couldn't read back.
        if u64::try_from(body.len()).unwrap_or(u64::MAX) > MAX_TEXT_FILE_BYTES {
            return Err(format!("{}: the drop-in for these families would exceed the maximum size", dropin_path.display()));
        }
        let orig_rec = read_pinned_record_in_gen(&gen_fd, &gen_path, invoker.uid)?;
        // Only a recorded drop-in is compared by digest; any other too large
        // to read whole is refused unread.
        let recorded = orig_rec.as_ref().is_some_and(|rec| rec.before.iter().any(|b| b.target == FONTCONFIG_REL));
        let existing = read_plain_pinned(&conf_d_fd, OsStr::new(DROPIN_NAME), &dropin_path, invoker.uid, recorded)?;

        if let Some(existing) = existing.as_ref() {
            if let Some(rec) = orig_rec.as_ref()
                && let Some(before) = rec.before.iter().find(|b| b.target == FONTCONFIG_REL)
            {
                if !matches_before_fontconfig(before, existing.disk(), rec.families.as_ref()) {
                    return Err(format!("{} was modified outside Mandara; leaving it untouched", dropin_path.display()));
                }
            } else if !matches!(existing, Plain::Text(text) if text.contains(FONTCONFIG_MARKER)) {
                return Err(format!(
                    "{} already exists and was not created by Mandara; leaving it untouched",
                    dropin_path.display()
                ));
            }
        }

        let new_digest = digest_tag(&body);
        let holds_body = matches!(&existing, Some(Plain::Text(text)) if *text == body);
        if holds_body
            && orig_rec.as_ref().is_some_and(|rec| {
                rec.before.iter().any(|b| {
                    b.target == FONTCONFIG_REL && b.written.as_deref() == Some(new_digest.as_str()) && b.pending_written.is_none()
                })
            })
        {
            return Ok(());
        }

        let mut pre_rec = orig_rec.clone().unwrap_or_default();
        if pre_rec.families.is_none() {
            pre_rec.families = Some(families.clone());
        }
        stage_fontconfig_before(&mut pre_rec, existing.as_ref().map(Plain::disk), &new_digest);
        write_pinned_record(&gen_fd, &gen_path, gen_st.st_uid, invoker, &mut pre_rec)?;

        if !holds_body
            && let Err(err) = write_file_pinned(&conf_d_fd, &conf_d_path, conf_d_st.st_uid, invoker, body.as_bytes())
        {
            let mut rollback = orig_rec.unwrap_or_default();
            rollback.tx_id = pre_rec.tx_id;
            let _ = write_pinned_record(&gen_fd, &gen_path, gen_st.st_uid, invoker, &mut rollback);
            return Err(err);
        }

        // Preserve `families` whenever other targets still rely on it for fallback
        // matching during restore; `FONTCONFIG_REL` carries its own `written` digest.
        if pre_rec.families.is_none() || pre_rec.before.iter().all(|b| b.target == FONTCONFIG_REL) {
            pre_rec.families = Some(families.clone());
        }
        set_written_in_mem(&mut pre_rec, FONTCONFIG_REL, &new_digest);
        write_pinned_record(&gen_fd, &gen_path, gen_st.st_uid, invoker, &mut pre_rec)
    }

    pub fn restore_for_invoker(invoker: &Invoker, config_dir: Option<&Path>) -> Result<(), String> {
        let Some((cfg_path, cfg_fd)) = resolve_pinned_cfg_dir(invoker, config_dir, false)? else {
            return Ok(());
        };
        let gen_dir = open_pinned_generated_dir(&cfg_fd, &cfg_path, invoker.uid)?;
        let _rec_lock = match gen_dir.as_ref() {
            Some((gen_path, gen_fd, _)) => acquire_pinned_record_lock(gen_fd, gen_path, invoker, false)?,
            None => None,
        };
        let mut record = match gen_dir.as_ref() {
            Some((gen_path, gen_fd, _)) => read_pinned_record_in_gen(gen_fd, gen_path, invoker.uid)?,
            None => None,
        };

        let fc_path = cfg_path.join("fontconfig");
        let Some((fc_fd, _)) = open_dir_pinned(&cfg_fd, OsStr::new("fontconfig"), &fc_path, invoker.uid)? else {
            return Ok(());
        };
        let conf_d_path = fc_path.join("conf.d");
        let Some((conf_d_fd, conf_d_st)) = open_dir_pinned(&fc_fd, OsStr::new("conf.d"), &conf_d_path, invoker.uid)? else {
            return Ok(());
        };
        let dropin_path = conf_d_path.join(DROPIN_NAME);
        let Some(on_disk) = read_plain_pinned(&conf_d_fd, OsStr::new(DROPIN_NAME), &dropin_path, invoker.uid, true)? else {
            if let (Some((gen_path, gen_fd, gen_st)), Some(rec)) = (gen_dir.as_ref(), record.as_mut())
                && rec.before.iter().any(|b| b.target == FONTCONFIG_REL)
            {
                rec.before.retain(|b| b.target != FONTCONFIG_REL);
                if rec.before.is_empty() {
                    rec.families = None;
                }
                write_pinned_record(gen_fd, gen_path, gen_st.st_uid, invoker, rec)?;
            }
            return Ok(());
        };

        if let Some(rec) = record.as_mut()
            && let Some(before) = rec.before.iter().find(|b| b.target == FONTCONFIG_REL).cloned()
        {
            let matched = matches_before_fontconfig(&before, on_disk.disk(), rec.families.as_ref());
            if !matched {
                if !before.created && before.value.as_deref().is_some_and(|old| on_disk.disk().holds(old)) {
                    rec.before.retain(|b| b.target != FONTCONFIG_REL);
                    if rec.before.is_empty() {
                        rec.families = None;
                    }
                    if let Some((gen_path, gen_fd, gen_st)) = gen_dir.as_ref() {
                        write_pinned_record(gen_fd, gen_path, gen_st.st_uid, invoker, rec)?;
                    }
                    return Ok(());
                }
                return Err(format!("{} was modified outside Mandara; leaving it untouched", dropin_path.display()));
            }
            if !before.created
                && let Some(orig) = &before.value
            {
                write_file_pinned(&conf_d_fd, &conf_d_path, conf_d_st.st_uid, invoker, orig.as_bytes())?;
            } else {
                fd_at::unlink_at(&conf_d_fd, OsStr::new(DROPIN_NAME), 0).map_err(|e| format!("{}: {e}", dropin_path.display()))?;
                let _ = fd_at::unlink_at(&fc_fd, OsStr::new("conf.d"), libc::AT_REMOVEDIR);
            }
            rec.before.retain(|b| b.target != FONTCONFIG_REL);
            if rec.before.is_empty() {
                rec.families = None;
            }
            if let Some((gen_path, gen_fd, gen_st)) = gen_dir.as_ref() {
                write_pinned_record(gen_fd, gen_path, gen_st.st_uid, invoker, rec)?;
            }
            return Ok(());
        }

        if !on_disk.text(&dropin_path)?.contains(FONTCONFIG_MARKER) {
            return Err(format!("{} was not written by Mandara; leaving it untouched", dropin_path.display()));
        }
        fd_at::unlink_at(&conf_d_fd, OsStr::new(DROPIN_NAME), 0).map_err(|e| format!("{}: {e}", dropin_path.display()))?;
        let _ = fd_at::unlink_at(&fc_fd, OsStr::new("conf.d"), libc::AT_REMOVEDIR);
        Ok(())
    }

    pub fn main(args: &[String]) -> i32 {
        let action = match Action::parse(args) {
            Ok(a) => a,
            Err(e) => {
                eprintln!("{e}");
                return EXIT_USAGE;
            }
        };
        // SAFETY: `geteuid` is a stateless POSIX query with no preconditions.
        if unsafe { libc::geteuid() } != ROOT_UID {
            eprintln!("fonts-admin must run as root");
            return EXIT_NOT_ROOT;
        }
        let invoker = match resolve_invoker() {
            Ok(i) => i,
            Err(e) => {
                eprintln!("{e}");
                return EXIT_FAILED;
            }
        };
        let res = match action {
            Action::Apply { families, config_dir } => apply_for_invoker(&invoker, config_dir.as_deref(), &families),
            Action::Restore { config_dir } => restore_for_invoker(&invoker, config_dir.as_deref()),
        };
        match res {
            Ok(()) => EXIT_OK,
            Err(e) => {
                eprintln!("{e}");
                EXIT_FAILED
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::cell::RefCell;

    #[derive(Default)]
    struct FakeGs(RefCell<std::collections::BTreeMap<String, String>>);

    impl FontGsettings for FakeGs {
        fn get(&self, key: &str) -> Result<GsettingsRead, String> {
            Ok(match self.0.borrow().get(key) {
                Some(v) => GsettingsRead::Value(v.clone()),
                None => GsettingsRead::Unavailable,
            })
        }
        fn set(&self, key: &str, value: &str) -> bool {
            self.0.borrow_mut().insert(key.into(), value.into());
            true
        }
    }

    fn gs_value(gs: &impl FontGsettings, key: &str) -> Option<String> {
        match gs.get(key).ok()? {
            GsettingsRead::Value(v) => Some(v),
            GsettingsRead::Unavailable | GsettingsRead::NoSchemas => None,
        }
    }

    fn families() -> Families {
        Families { ui: "Inter".into(), display: "Alexandria".into(), arabic: "Alexandria".into(), mono: "CaskaydiaCove Nerd Font Mono".into(), fallback: Vec::new() }
    }

    #[test]
    fn qt_fonts_are_one_quoted_string_and_kde_fonts_are_not() {
        let f = families();
        assert_eq!(f.qt_font(&f.ui), "\"Inter,11,-1,5,50,0,0,0,0,0\"");
        assert_eq!(f.kde_font(&f.ui), "Inter,11,-1,5,50,0,0,0,0,0");
        assert_eq!(ini_quote("a\"b\\c\nd"), "\"a\\\"b\\\\c\\nd\"");
        // What is written is what `expected_ini` expects back.
        assert_eq!(expected_ini("qt6ct/qt6ct.conf", "general", &f), Some(f.qt_font(&f.ui)));
        assert_eq!(expected_ini("qt5ct/qt5ct.conf", "fixed", &f), Some(f.qt_font(&f.mono)));
    }

    #[test]
    fn apply_and_restore_round_trip() {
        let root = tempfile::tempdir().unwrap();
        let env = ApplyEnv::under(root.path());
        let cfg = &env.config;
        std::fs::create_dir_all(cfg.join("gtk-3.0")).unwrap();
        std::fs::create_dir_all(cfg.join("qt6ct")).unwrap();
        std::fs::write(cfg.join("gtk-3.0/settings.ini"), "[Settings]\ngtk-font-name=Old 10\n").unwrap();
        std::fs::write(cfg.join("qt6ct/qt6ct.conf"), "[Fonts]\ngeneral=Old,10,-1,5,50,0,0,0,0,0\n").unwrap();
        let gs = FakeGs::default();
        gs.0.borrow_mut().insert("font-name".into(), "Old 10".into());
        gs.0.borrow_mut().insert("document-font-name".into(), "OldDoc 10".into());
        gs.0.borrow_mut().insert("monospace-font-name".into(), "OldMono 10".into());

        let targets = Targets { fontconfig: true, gtk: true, qt: true, kde: true, browsers: true };
        let report = apply(&families(), targets, &env, &gs).unwrap();
        assert!(report.changed.iter().any(|c| c.contains("fontconfig")));
        assert!(cfg.join(FONTCONFIG_REL).exists());
        assert!(std::fs::read_to_string(cfg.join("gtk-3.0/settings.ini")).unwrap().contains("Inter 11"));
        assert_eq!(gs_value(&gs, "font-name").as_deref(), Some("Inter 11"));
        let qt = std::fs::read_to_string(cfg.join("qt6ct/qt6ct.conf")).unwrap();
        assert!(qt.contains("general=\"Inter,11,-1,5,50,0,0,0,0,0\"\n"), "{qt}");
        assert!(active(&env));

        let back = restore(&env, &gs).unwrap();
        assert!(back.changed.iter().any(|c| c.contains("gtk-3.0")));
        assert_eq!(std::fs::read_to_string(cfg.join("gtk-3.0/settings.ini")).unwrap(), "[Settings]\ngtk-font-name=Old 10\n");
        assert_eq!(gs_value(&gs, "font-name").as_deref(), Some("Old 10"));
        assert!(!cfg.join(FONTCONFIG_REL).exists());
        assert_eq!(std::fs::read_to_string(cfg.join("qt6ct/qt6ct.conf")).unwrap(), "[Fonts]\ngeneral=Old,10,-1,5,50,0,0,0,0,0\n", "the quoted value is recognised as Mandara's and undone");
        assert!(!active(&env));
    }

    /// A stop between groups leaves whole groups only, each in the record,
    /// so a later apply finishes the job and a restore undoes all of it.
    #[test]
    fn a_stopped_apply_writes_no_further_group_and_stays_restorable() {
        let root = tempfile::tempdir().unwrap();
        let env = ApplyEnv::under(root.path());
        let cfg = &env.config;
        std::fs::create_dir_all(cfg.join("gtk-3.0")).unwrap();
        std::fs::write(cfg.join("gtk-3.0/settings.ini"), "[Settings]\ngtk-font-name=Old 10\n").unwrap();
        let gs = FakeGs::default();
        gs.0.borrow_mut().insert("font-name".into(), "Old 10".into());
        let targets = Targets { fontconfig: true, gtk: true, qt: false, kde: false, browsers: false };

        // Stopped before it starts: nothing is touched, not even the record.
        apply_checked_until(&families(), targets, &env, &gs, &|| true).unwrap();
        assert!(!cfg.join(FONTCONFIG_REL).exists());
        assert!(!active(&env));

        // Stopped once fontconfig is written: GTK is never started.
        let fc = cfg.join(FONTCONFIG_REL);
        apply_checked_until(&families(), targets, &env, &gs, &|| fc.exists()).unwrap();
        assert!(fc.exists());
        assert_eq!(std::fs::read_to_string(cfg.join("gtk-3.0/settings.ini")).unwrap(), "[Settings]\ngtk-font-name=Old 10\n");
        assert!(!cfg.join("gtk-4.0/settings.ini").exists(), "no half-written GTK group");
        assert_eq!(gs_value(&gs, "font-name").as_deref(), Some("Old 10"));
        assert!(active(&env), "what was written is owned");

        apply(&families(), targets, &env, &gs).unwrap();
        assert_eq!(gs_value(&gs, "font-name").as_deref(), Some("Inter 11"));
        restore(&env, &gs).unwrap();
        assert!(!fc.exists());
        assert_eq!(std::fs::read_to_string(cfg.join("gtk-3.0/settings.ini")).unwrap(), "[Settings]\ngtk-font-name=Old 10\n");
        assert_eq!(gs_value(&gs, "font-name").as_deref(), Some("Old 10"));
        assert!(!active(&env));
    }

    /// An entry owned only through the record's families (an older or
    /// interrupted record) in a group a stopped apply never reaches is
    /// still restored: the old families' value is pinned to it before the
    /// new families are recorded.
    #[test]
    fn a_group_a_stopped_apply_skips_still_restores_its_old_value() {
        let root = tempfile::tempdir().unwrap();
        let env = ApplyEnv::under(root.path());
        let cfg = &env.config;
        let old = families();
        let next = Families { ui: "Noto Sans".into(), display: "Noto Serif".into(), arabic: "Noto Naskh Arabic".into(), mono: "Noto Sans Mono".into(), fallback: Vec::new() };
        std::fs::create_dir_all(cfg.join("gtk-3.0")).unwrap();
        std::fs::write(cfg.join("gtk-3.0/settings.ini"), format!("[Settings]\ngtk-font-name={}\n", old.gtk_ui())).unwrap();
        let fc = cfg.join(FONTCONFIG_REL);
        write(&fc, &fontconfig_body(&old)).unwrap();
        let gs = FakeGs::default();
        gs.0.borrow_mut().insert("font-name".into(), old.gtk_ui());
        let pending = |target: &str, group: &str, value: Option<&str>, created: bool| Before { target: target.into(), group: group.into(), value: value.map(Into::into), created, written: None, pending_written: None };
        let mut record = Record {
            tx_id: 0,
            families: Some(old.clone()),
            before: vec![
                pending(FONTCONFIG_REL, "fontconfig", None, true),
                pending("gtk-3.0/settings.ini::gtk-font-name", "gtk", Some("Old 10"), false),
                pending("gsettings:font-name", "gtk", Some("Old 10"), false),
            ],
        };
        persist_record(&env, &mut record).unwrap();

        // Switched off once Fontconfig holds the new families: GTK never runs.
        let targets = Targets { fontconfig: true, gtk: true, qt: false, kde: false, browsers: false };
        let next_body = fontconfig_body(&next);
        apply_checked_until(&next, targets, &env, &gs, &|| std::fs::read_to_string(&fc).is_ok_and(|t| t == next_body)).unwrap();
        assert_eq!(std::fs::read_to_string(cfg.join("gtk-3.0/settings.ini")).unwrap(), format!("[Settings]\ngtk-font-name={}\n", old.gtk_ui()), "GTK was skipped");

        let back = restore(&env, &gs).unwrap();
        assert!(back.kept.is_empty(), "nothing taken for the user's own: {:?}", back.kept);
        assert_eq!(std::fs::read_to_string(cfg.join("gtk-3.0/settings.ini")).unwrap(), "[Settings]\ngtk-font-name=Old 10\n");
        assert_eq!(gs_value(&gs, "font-name").as_deref(), Some("Old 10"));
        assert!(!fc.exists());
        assert!(!active(&env));
    }

    /// A write cut short after pinning (the process gone between the write
    /// and its record update) still restores: the value about to land is
    /// saved as Mandara's before each overwrite, for INI files, gsettings
    /// and the Fontconfig drop-in alike, beside the pinned old value.
    #[test]
    fn a_write_cut_short_after_pinning_still_restores() {
        use std::os::unix::fs::PermissionsExt as _;
        // Root writes through a read-only folder, so the cut can't be staged.
        if unsafe { libc::geteuid() } == 0 {
            return;
        }
        let root = tempfile::tempdir().unwrap();
        let env = ApplyEnv::under(root.path());
        let cfg = &env.config;
        let old = families();
        let next = Families { ui: "Noto Sans".into(), display: "Noto Serif".into(), arabic: "Noto Naskh Arabic".into(), mono: "Noto Sans Mono".into(), fallback: Vec::new() };
        let gtk = cfg.join("gtk-3.0");
        std::fs::create_dir_all(&gtk).unwrap();
        std::fs::write(gtk.join("settings.ini"), format!("[Settings]\ngtk-font-name={}\n", old.gtk_ui())).unwrap();
        let fc = cfg.join(FONTCONFIG_REL);
        write(&fc, &fontconfig_body(&old)).unwrap();
        let gs = FakeGs::default();
        gs.0.borrow_mut().insert("font-name".into(), old.gtk_ui());
        let entry = |target: &str, group: &str, value: Option<&str>, created: bool| Before { target: target.into(), group: group.into(), value: value.map(Into::into), created, written: None, pending_written: None };
        let mut record = Record {
            tx_id: 0,
            families: Some(old.clone()),
            before: vec![
                entry(FONTCONFIG_REL, "fontconfig", None, true),
                entry("gtk-3.0/settings.ini::gtk-font-name", "gtk", Some("Old 10"), false),
                entry("gsettings:font-name", "gtk", Some("Old 10"), false),
            ],
        };
        persist_record(&env, &mut record).unwrap();

        // Every write fails where it would land: the folders are read-only
        // and gsettings refuses.
        let read_only = |dir: &Path, mode| std::fs::set_permissions(dir, std::fs::Permissions::from_mode(mode)).unwrap();
        let conf_d = fc.parent().unwrap().to_path_buf();
        read_only(&gtk, 0o500);
        read_only(&conf_d, 0o500);
        let targets = Targets { fontconfig: true, gtk: true, qt: false, kde: false, browsers: false };
        assert!(apply(&next, targets, &env, &FailSetGs(FakeGs(RefCell::new(gs.0.borrow().clone())))).is_err());
        read_only(&gtk, 0o700);
        read_only(&conf_d, 0o700);
        let saved = load(&env.record).unwrap().unwrap();
        for b in saved.before.iter().filter(|b| b.target != "gtk-4.0/settings.ini::gtk-font-name") {
            assert!(b.written.is_some(), "the old value pinned: {}", b.target);
            assert!(b.pending_written.is_some(), "the new one staged: {}", b.target);
        }

        // The writes had landed after all.
        std::fs::write(gtk.join("settings.ini"), format!("[Settings]\ngtk-font-name={}\n", next.gtk_ui())).unwrap();
        write(&fc, &fontconfig_body(&next)).unwrap();
        gs.0.borrow_mut().insert("font-name".into(), next.gtk_ui());
        // Another apply is cut short before it writes anything: the staged
        // value it finds on disk becomes Mandara's last write.
        let third = Families { ui: "Cairo".into(), ..next.clone() };
        read_only(&gtk, 0o500);
        read_only(&conf_d, 0o500);
        assert!(apply(&third, targets, &env, &FailSetGs(FakeGs(RefCell::new(gs.0.borrow().clone())))).is_err());
        read_only(&gtk, 0o700);
        read_only(&conf_d, 0o700);
        // Restore still knows what is there.
        let back = restore(&env, &gs).unwrap();
        assert!(back.kept.is_empty(), "nothing taken for the user's own: {:?}", back.kept);
        assert_eq!(std::fs::read_to_string(gtk.join("settings.ini")).unwrap(), "[Settings]\ngtk-font-name=Old 10\n");
        assert_eq!(gs_value(&gs, "font-name").as_deref(), Some("Old 10"));
        assert!(!fc.exists());
        assert!(!active(&env));
    }

    /// The same cut in a Flatpak app's drop-in, whose record goes by the
    /// journal: replayed with no checkpoint after it (the process gone),
    /// the staged write found landed is still Mandara's last, and restore
    /// takes the drop-in back.
    #[test]
    fn a_flatpak_write_cut_short_still_restores_from_the_journal() {
        use std::os::unix::fs::PermissionsExt as _;
        // Root writes through a read-only folder, so the cut can't be staged.
        if unsafe { libc::geteuid() } == 0 {
            return;
        }
        let root = tempfile::tempdir().unwrap();
        let mut env = ApplyEnv::under(&root.path().join("home"));
        env.flatpak_apps = Some(root.path().join("flatpak"));
        let target = format!("{FLATPAK_PREFIX}org.test.App");
        let path = fontconfig_target_path(&env, &target).unwrap();
        let old = families();
        let next = Families { ui: "Noto Sans".into(), ..old.clone() };
        let third = Families { ui: "Cairo".into(), ..old.clone() };
        let (next_body, third_body) = (fontconfig_body(&next), fontconfig_body(&third));
        // An apply staged `next`, which landed before it was recorded.
        write(&path, &next_body).unwrap();
        let mut record = Record {
            tx_id: 1,
            families: Some(old.clone()),
            before: vec![Before {
                target: target.clone(),
                group: "fontconfig".into(),
                value: None,
                created: true,
                written: Some(digest_tag(&fontconfig_body(&old))),
                pending_written: Some(digest_tag(&next_body)),
            }],
        };
        save_record(&env, &record).unwrap();
        // The next one stages `third` in the journal; its write fails and
        // nothing is checkpointed after.
        let conf_d = path.parent().unwrap();
        let mode = |m| std::fs::set_permissions(conf_d, std::fs::Permissions::from_mode(m)).unwrap();
        mode(0o500);
        let mut journal = RecordJournal::open(&env.record, record.tx_id + 1, &record).unwrap();
        let staged = apply_fontconfig_at(&env, &mut record, &mut Report::default(), Some(&mut journal), &target, &path, &third_body, &digest_tag(&third_body));
        drop(journal);
        mode(0o700);
        assert!(staged.is_err());
        let replayed = load_with_journal(&env.record).unwrap().unwrap();
        assert_eq!(replayed.before[0].written, Some(digest_tag(&next_body)), "the landed write is Mandara's");
        assert_eq!(replayed.before[0].pending_written, Some(digest_tag(&third_body)));
        let back = restore(&env, &FakeGs::default()).unwrap();
        assert!(back.kept.is_empty(), "nothing taken for the user's own: {:?}", back.kept);
        assert!(!path.exists());
    }

    /// A drop-in too large to read is refused before any of it is read:
    /// past what a digest covers, or when no digest is any use (here a
    /// write-only handle shows whether a read was tried).
    #[test]
    fn an_oversized_drop_in_is_refused_unread() {
        let root = tempfile::tempdir().unwrap();
        let path = root.path().join("big.conf");
        let unreadable = || std::fs::OpenOptions::new().create(true).truncate(true).write(true).open(&path).unwrap();
        let refused = |result: Result<Plain, String>| result.err().is_some_and(|e| e.ends_with("file exceeds maximum size"));
        assert!(refused(plain_from(unreadable(), MAX_DIGEST_BYTES + 1, &path, true)));
        assert!(refused(plain_from(unreadable(), MAX_TEXT_FILE_BYTES + 1, &path, false)));
        // Within both caps, it is read (and here the read fails).
        assert!(!refused(plain_from(unreadable(), MAX_TEXT_FILE_BYTES + 1, &path, true)));
        assert!(!refused(plain_from(unreadable(), MAX_TEXT_FILE_BYTES, &path, false)));
    }

    /// Typography switched off while an apply gets ready: the groups no
    /// longer selected aren't restored by it, and stay owned for a later
    /// restore.
    #[test]
    fn a_stop_before_restoring_deselected_groups_leaves_them_owned() {
        let root = tempfile::tempdir().unwrap();
        let env = ApplyEnv::under(root.path());
        let cfg = &env.config;
        std::fs::create_dir_all(cfg.join("gtk-3.0")).unwrap();
        std::fs::write(cfg.join("gtk-3.0/settings.ini"), "[Settings]\ngtk-font-name=Old 10\n").unwrap();
        let gs = FakeGs::default();
        gs.0.borrow_mut().insert("font-name".into(), "Old 10".into());
        let both = Targets { fontconfig: true, gtk: true, qt: false, kde: false, browsers: false };
        apply(&families(), both, &env, &gs).unwrap();
        let fonts_only = Targets { gtk: false, ..both };

        // Asked before it starts and once it holds the lock, then switched off.
        let asked = std::cell::Cell::new(0);
        let stop = || {
            asked.set(asked.get() + 1);
            asked.get() > 2
        };
        apply_checked_until(&families(), fonts_only, &env, &gs, &stop).unwrap();
        assert_eq!(gs_value(&gs, "font-name").as_deref(), Some("Inter 11"), "GTK not restored");
        assert!(load(&env.record).unwrap().unwrap().before.iter().any(|b| b.group == "gtk"));

        apply(&families(), fonts_only, &env, &gs).unwrap();
        assert_eq!(gs_value(&gs, "font-name").as_deref(), Some("Old 10"));
        assert_eq!(std::fs::read_to_string(cfg.join("gtk-3.0/settings.ini")).unwrap(), "[Settings]\ngtk-font-name=Old 10\n");
    }

    /// Families long enough to make a Fontconfig drop-in past the read cap
    /// get none, and one that large an older build wrote still restores,
    /// by its digest or by the record's families.
    #[test]
    fn a_drop_in_too_large_to_read_is_never_written_and_still_restores() {
        let root = tempfile::tempdir().unwrap();
        let env = ApplyEnv::under(root.path());
        let fc = env.config.join(FONTCONFIG_REL);
        let gs = FakeGs::default();
        // A name escaped five-fold into the XML: the record still fits.
        let huge = Families { ui: "&".repeat(1024 * 1024), ..families() };
        let fonts = Targets { fontconfig: true, gtk: false, qt: false, kde: false, browsers: false };
        let err = apply_checked(&huge, fonts, &env, &gs).unwrap_err();
        assert!(err.host_fontconfig_failed);
        assert!(!fc.exists());

        let body = fontconfig_body(&huge);
        assert!(u64::try_from(body.len()).unwrap() > MAX_TEXT_FILE_BYTES);
        for written in [Some(digest_tag(&body)), None] {
            write(&fc, &body).unwrap();
            let mut record = Record {
                tx_id: 0,
                families: Some(huge.clone()),
                before: vec![Before { target: FONTCONFIG_REL.into(), group: "fontconfig".into(), value: None, created: true, written: written.clone(), pending_written: None }],
            };
            persist_record(&env, &mut record).unwrap();
            let back = restore(&env, &gs).unwrap();
            assert!(back.kept.is_empty(), "{written:?}");
            assert!(!fc.exists(), "{written:?}");
            assert!(!active(&env));
        }
        // Someone else's file that large is left alone.
        for written in [Some(digest_tag(&body)), None] {
            write(&fc, &body.replace("Mandara", "Mandarb")).unwrap();
            let mut record = Record {
                tx_id: 0,
                families: Some(huge.clone()),
                before: vec![Before { target: FONTCONFIG_REL.into(), group: "fontconfig".into(), value: None, created: true, written: written.clone(), pending_written: None }],
            };
            persist_record(&env, &mut record).unwrap();
            assert_eq!(restore(&env, &gs).unwrap().kept, [FONTCONFIG_REL], "{written:?}");
            assert!(fc.exists());
        }
        // A recorded one that large is replaced by a new apply.
        write(&fc, &body).unwrap();
        let mut record = Record {
            tx_id: 0,
            families: Some(huge.clone()),
            before: vec![Before { target: FONTCONFIG_REL.into(), group: "fontconfig".into(), value: None, created: true, written: Some(digest_tag(&body)), pending_written: None }],
        };
        persist_record(&env, &mut record).unwrap();
        apply(&families(), fonts, &env, &gs).unwrap();
        assert_eq!(std::fs::read_to_string(&fc).unwrap(), fontconfig_body(&families()));
        restore(&env, &gs).unwrap();
        assert!(!fc.exists());

        // The administrator helper: the same refusal, the same restore.
        let home = root.path().join("home");
        let cfg_dir = home.join(".config");
        std::fs::create_dir_all(&cfg_dir).unwrap();
        let env = ApplyEnv { config: cfg_dir.clone(), record: cfg_dir.join("mandara/generated").join(RECORD_FILE), flatpak_apps: None };
        let invoker = admin::Invoker { uid: unsafe { libc::geteuid() }, gid: unsafe { libc::getegid() }, home };
        assert!(admin::apply_for_invoker(&invoker, Some(&cfg_dir), &huge).is_err());
        let fc = cfg_dir.join(FONTCONFIG_REL);
        assert!(!fc.exists());
        admin::apply_for_invoker(&invoker, Some(&cfg_dir), &families()).unwrap();
        write(&fc, &body).unwrap();
        let mut record = load(&env.record).unwrap().unwrap();
        record.before.iter_mut().find(|b| b.target == FONTCONFIG_REL).unwrap().written = Some(digest_tag(&body));
        persist_record(&env, &mut record).unwrap();
        admin::restore_for_invoker(&invoker, Some(&cfg_dir)).unwrap();
        assert!(!fc.exists());
    }

    /// Pinning reads a Fontconfig drop-in only as a plain file: a symlink
    /// (even to the old body) or a pipe pins nothing, and a pipe with no
    /// writer doesn't hold the record lock forever.
    #[test]
    fn pinning_reads_only_a_regular_fontconfig_file() {
        let old = families();
        let next = Families { ui: "Noto Sans".into(), ..old.clone() };
        let pin = |make: &dyn Fn(&Path)| {
            let root = tempfile::tempdir().unwrap();
            let env = ApplyEnv::under(root.path());
            let fc = env.config.join(FONTCONFIG_REL);
            std::fs::create_dir_all(fc.parent().unwrap()).unwrap();
            make(&fc);
            let mut before = [Before { target: FONTCONFIG_REL.into(), group: "fontconfig".into(), value: None, created: true, written: None, pending_written: None }];
            pin_ownership(&env, &mut before, Some(&old), &next);
            before[0].written.clone()
        };
        let body = fontconfig_body(&old);
        assert_eq!(pin(&|fc| std::fs::write(fc, &body).unwrap()), Some(digest_tag(&body)), "the old body as a file is pinned");
        assert_eq!(
            pin(&|fc| {
                let elsewhere = fc.with_file_name("elsewhere.conf");
                std::fs::write(&elsewhere, &body).unwrap();
                std::os::unix::fs::symlink(&elsewhere, fc).unwrap();
            }),
            None,
            "a symlink is not followed"
        );
        assert_eq!(
            pin(&|fc| {
                let path = std::ffi::CString::new(fc.as_os_str().as_encoded_bytes()).unwrap();
                // SAFETY: a valid, NUL-terminated path.
                assert_eq!(unsafe { libc::mkfifo(path.as_ptr(), 0o600) }, 0);
            }),
            None,
            "a pipe is neither waited on nor pinned"
        );
    }

    /// Restore reads the drop-in like pinning does: a symlink a sandboxed
    /// app put there is neither followed nor removed, and a pipe isn't
    /// waited on under the record lock. The entry stays for a later restore.
    #[test]
    fn restore_reads_only_a_regular_fontconfig_file() {
        let old = families();
        let body = fontconfig_body(&old);
        let restore = |make: &dyn Fn(&Path)| {
            let root = tempfile::tempdir().unwrap();
            let env = ApplyEnv::under(root.path());
            let fc = env.config.join(FONTCONFIG_REL);
            std::fs::create_dir_all(fc.parent().unwrap()).unwrap();
            make(&fc);
            let mut record = Record { tx_id: 0, families: Some(old.clone()), before: vec![Before { target: FONTCONFIG_REL.into(), group: "fontconfig".into(), value: None, created: true, written: Some(digest_tag(&body)), pending_written: None }] };
            let result = restore_groups_inner(&env, &FakeGs::default(), &mut record, None);
            (result.map(drop).map_err(|e| e.host_fontconfig_failed), record.before.len(), std::fs::symlink_metadata(&fc).is_ok(), root)
        };
        let (result, kept, there, _root) = restore(&|fc| std::fs::write(fc, &body).unwrap());
        assert_eq!((result, kept, there), (Ok(()), 0, false), "our own file is removed");
        let (result, kept, there, root) = restore(&|fc| {
            let elsewhere = fc.with_file_name("elsewhere.conf");
            std::fs::write(&elsewhere, &body).unwrap();
            std::os::unix::fs::symlink(&elsewhere, fc).unwrap();
        });
        assert_eq!((result, kept, there), (Err(true), 1, true), "a symlink is reported and left, its entry kept");
        assert!(root.path().join("config").join(FONTCONFIG_REL).with_file_name("elsewhere.conf").exists());
        let (result, kept, there, _root) = restore(&|fc| {
            let path = std::ffi::CString::new(fc.as_os_str().as_encoded_bytes()).unwrap();
            // SAFETY: a valid, NUL-terminated path.
            assert_eq!(unsafe { libc::mkfifo(path.as_ptr(), 0o600) }, 0);
        });
        assert_eq!((result, kept, there), (Err(true), 1, true), "a pipe isn't waited on");
    }

    #[test]
    fn a_stopped_reconcile_neither_applies_nor_restores() {
        let root = tempfile::tempdir().unwrap();
        let env = ApplyEnv::under(root.path());
        let gs = FakeGs::default();
        let mut cfg = mandara_config::ShellConfig::default();
        cfg.typography.sync.enabled = true;
        reconcile_checked_until(&cfg, &env, &gs, &|| true).unwrap();
        assert!(!env.config.join(FONTCONFIG_REL).exists());
        reconcile_checked_until(&cfg, &env, &gs, &|| false).unwrap();
        assert!(env.config.join(FONTCONFIG_REL).exists());
        cfg.typography.sync.enabled = false;
        reconcile_checked_until(&cfg, &env, &gs, &|| true).unwrap();
        assert!(env.config.join(FONTCONFIG_REL).exists(), "a stopped restore leaves what sync wrote");
        reconcile_checked_until(&cfg, &env, &gs, &|| false).unwrap();
        assert!(!env.config.join(FONTCONFIG_REL).exists());
    }

    #[test]
    fn master_off_via_reconcile_restores() {
        let root = tempfile::tempdir().unwrap();
        let env = ApplyEnv::under(root.path());
        let gs = FakeGs::default();
        let mut cfg = mandara_config::ShellConfig::default();
        cfg.typography.sync.enabled = true;
        reconcile(&cfg, &env, &gs).unwrap();
        assert!(env.config.join(FONTCONFIG_REL).exists());
        cfg.typography.sync.enabled = false;
        reconcile(&cfg, &env, &gs).unwrap();
        assert!(!env.config.join(FONTCONFIG_REL).exists());
    }

    #[test]
    fn turning_off_one_target_restores_only_that_group() {
        let root = tempfile::tempdir().unwrap();
        let env = ApplyEnv::under(root.path());
        let gs = FakeGs::default();
        let all = Targets { fontconfig: true, gtk: true, qt: false, kde: false, browsers: false };
        apply(&families(), all, &env, &gs).unwrap();
        assert!(env.config.join(FONTCONFIG_REL).exists());
        assert!(env.config.join("gtk-3.0/settings.ini").exists());
        let no_fc = Targets { fontconfig: false, gtk: true, qt: false, kde: false, browsers: false };
        apply(&families(), no_fc, &env, &gs).unwrap();
        assert!(!env.config.join(FONTCONFIG_REL).exists(), "fontconfig taken back");
        assert!(env.config.join("gtk-3.0/settings.ini").exists(), "gtk stays");
    }

    /// gsettings that refuse every set — used to prove ownership is retained.
    struct FailSetGs(FakeGs);

    impl FontGsettings for FailSetGs {
        fn get(&self, key: &str) -> Result<GsettingsRead, String> {
            self.0.get(key)
        }
        fn set(&self, _key: &str, _value: &str) -> bool {
            false
        }
    }

    struct FailGetGs(FakeGs);

    impl FontGsettings for FailGetGs {
        fn get(&self, _key: &str) -> Result<GsettingsRead, String> {
            Err("gsettings temporarily unavailable".into())
        }
        fn set(&self, key: &str, value: &str) -> bool {
            self.0.set(key, value)
        }
    }

    #[test]
    fn apply_checkpoints_before_later_target_fails() {
        let root = tempfile::tempdir().unwrap();
        let env = ApplyEnv::under(root.path());
        let gs = FailSetGs(FakeGs::default());
        gs.0.0.borrow_mut().insert("font-name".into(), "Old 10".into());
        let targets = Targets { fontconfig: true, gtk: true, qt: false, kde: false, browsers: false };
        assert!(apply(&families(), targets, &env, &gs).is_err());
        assert!(env.config.join(FONTCONFIG_REL).exists(), "fontconfig already written");
        assert!(active(&env), "ownership persisted for restore");
        let record = load(&env.record).unwrap().expect("record");
        assert!(record.before.iter().any(|b| b.target == FONTCONFIG_REL));
        assert!(record.before.iter().any(|b| b.target == "gsettings:font-name"));
    }

    #[test]
    fn gsettings_restore_failure_keeps_ownership() {
        let root = tempfile::tempdir().unwrap();
        let env = ApplyEnv::under(root.path());
        let gs = FakeGs::default();
        gs.0.borrow_mut().insert("font-name".into(), "Old 10".into());
        let targets = Targets { fontconfig: false, gtk: true, qt: false, kde: false, browsers: false };
        apply(&families(), targets, &env, &gs).unwrap();
        assert_eq!(gs_value(&gs, "font-name").as_deref(), Some("Inter 11"));
        let failing = FailSetGs(FakeGs(RefCell::new(gs.0.borrow().clone())));
        assert!(restore(&env, &failing).is_err());
        assert!(active(&env), "failed restore must keep the record");
        let record = load(&env.record).unwrap().expect("record");
        assert!(record.before.iter().any(|b| b.target == "gsettings:font-name"));
    }

    /// `gsettings` that finds no schemas now, though it did at the apply.
    struct NoSchemasGs;

    impl FontGsettings for NoSchemasGs {
        fn get(&self, _key: &str) -> Result<GsettingsRead, String> {
            Ok(GsettingsRead::NoSchemas)
        }
        fn set(&self, _key: &str, _value: &str) -> bool {
            false
        }
    }

    #[test]
    fn missing_schemas_skip_an_apply_but_never_lose_the_old_font() {
        let root = tempfile::tempdir().unwrap();
        let env = ApplyEnv::under(root.path());
        let targets = Targets { fontconfig: false, gtk: true, qt: false, kde: false, browsers: false };
        apply(&families(), targets, &env, &NoSchemasGs).unwrap();
        let gs = FakeGs::default();
        gs.0.borrow_mut().insert("font-name".into(), "Old 10".into());
        apply(&families(), targets, &env, &gs).unwrap();
        assert_eq!(gs_value(&gs, "font-name").as_deref(), Some("Inter 11"));
        assert!(restore(&env, &NoSchemasGs).is_err(), "not restored, and it says so");
        restore(&env, &gs).unwrap();
        assert_eq!(gs_value(&gs, "font-name").as_deref(), Some("Old 10"));
    }

    #[test]
    fn selective_restore_reasserts_family_metadata() {
        let root = tempfile::tempdir().unwrap();
        let env = ApplyEnv::under(root.path());
        let gs = FakeGs::default();
        let fc_only = Targets { fontconfig: true, gtk: false, qt: false, kde: false, browsers: false };
        apply(&families(), fc_only, &env, &gs).unwrap();
        let gtk_only = Targets { fontconfig: false, gtk: true, qt: false, kde: false, browsers: false };
        apply(&families(), gtk_only, &env, &gs).unwrap();
        let record = load(&env.record).unwrap().expect("record");
        assert_eq!(record.families.as_ref(), Some(&families()), "gtk apply after dropping fontconfig keeps family metadata");
        assert!(record.before.iter().any(|b| b.group == "gtk"));
        assert!(!record.before.iter().any(|b| b.group == "fontconfig"));
    }

    #[test]
    fn gsettings_read_failure_keeps_ownership() {
        let root = tempfile::tempdir().unwrap();
        let env = ApplyEnv::under(root.path());
        let gs = FakeGs::default();
        gs.0.borrow_mut().insert("font-name".into(), "Old 10".into());
        let targets = Targets { fontconfig: false, gtk: true, qt: false, kde: false, browsers: false };
        apply(&families(), targets, &env, &gs).unwrap();
        let failing = FailGetGs(FakeGs(RefCell::new(gs.0.borrow().clone())));
        assert!(restore(&env, &failing).is_err());
        assert!(active(&env));
        assert!(load(&env.record).unwrap().unwrap().before.iter().any(|b| b.target == "gsettings:font-name"));
    }

    #[test]
    fn an_unreadable_or_corrupt_record_is_never_discarded() {
        let root = tempfile::tempdir().unwrap();
        let env = ApplyEnv::under(root.path());
        let gs = FakeGs::default();
        assert_eq!(load(&env.record), Ok(None), "absent is not an error");
        std::fs::write(&env.record, b"{ not json").unwrap();
        assert!(restore(&env, &gs).is_err());
        assert!(apply(&families(), Targets { fontconfig: true, ..Targets::default() }, &env, &gs).is_err());
        assert_eq!(std::fs::read(&env.record).unwrap(), b"{ not json", "the corrupt record stays for the user to recover");
        assert!(active(&env));
        std::fs::remove_file(&env.record).unwrap();
        std::fs::create_dir(&env.record).unwrap();
        assert!(restore(&env, &gs).is_err(), "a record that can't be read is an error");
        assert!(env.record.is_dir());
    }

    #[test]
    fn restore_compares_against_what_each_target_last_got() {
        let root = tempfile::tempdir().unwrap();
        let env = ApplyEnv::under(root.path());
        let gs = FakeGs::default();
        std::fs::create_dir_all(env.config.join("gtk-3.0")).unwrap();
        std::fs::write(env.config.join("gtk-3.0/settings.ini"), "[Settings]\ngtk-font-name=Old 10\n").unwrap();
        let both = Targets { fontconfig: true, gtk: true, ..Targets::default() };
        apply(&families(), both, &env, &gs).unwrap();
        // The family changes while GTK is switched off: GTK still holds the
        // old Mandara value and must be undone, not kept as a user edit.
        let moved = Families { ui: "Cairo".into(), ..families() };
        let report = apply(&moved, Targets { fontconfig: true, ..Targets::default() }, &env, &gs).unwrap();
        assert_eq!(std::fs::read_to_string(env.config.join("gtk-3.0/settings.ini")).unwrap(), "[Settings]\ngtk-font-name=Old 10\n");
        assert!(!report.kept.iter().any(|k| k.contains("gtk-3.0")), "{report:?}");
        assert!(std::fs::read_to_string(env.config.join(FONTCONFIG_REL)).unwrap().contains("Cairo"));
        let record = load(&env.record).unwrap().expect("record");
        let fc = record.before.iter().find(|b| b.target == FONTCONFIG_REL).unwrap();
        assert!(fc.written.as_deref().is_some_and(|w| w.starts_with(DIGEST_PREFIX)));
        assert!(matches_written_fontconfig(fc.written.as_deref(), Disk::Text(&fontconfig_body(&moved)), None));
    }

    #[test]
    fn fontconfig_includes_arabic_rules_and_flatpak_round_trip() {
        let root = tempfile::tempdir().unwrap();
        let flatpak = root.path().join("var-app");
        std::fs::create_dir_all(flatpak.join("app.rufin.rufin/config")).unwrap();
        let mut env = ApplyEnv::under(root.path());
        env.flatpak_apps = Some(flatpak.clone());
        let gs = FakeGs::default();
        let f = families();
        let body = fontconfig_body(&f);
        assert!(body.contains("<edit name=\"mandara_ar\" mode=\"assign\">"));
        assert!(body.contains("<int>0x0600</int>"));
        assert!(!body.contains("<test name=\"lang\""));
        assert!(body.contains("<string>Alexandria</string>"));
        assert!(body.contains("<string>Adwaita Sans</string>"));
        assert!(body.contains("<string>Inter</string>"));

        let targets = Targets { fontconfig: true, gtk: false, qt: false, kde: false, browsers: false };
        let report = apply(&f, targets, &env, &gs).unwrap();
        let fp_conf = flatpak.join("app.rufin.rufin/config").join(FONTCONFIG_REL);
        assert!(fp_conf.exists(), "flatpak app receives fontconfig drop-in");
        assert!(report.changed.iter().any(|c| c == "flatpak:app.rufin.rufin"));

        restore(&env, &gs).unwrap();
        assert!(!fp_conf.exists(), "flatpak fontconfig drop-in cleanly removed on restore");
    }

    /// The rules as Mandara wrote them up to 0.78.0, one nested check per
    /// Arabic character.
    fn nested_fontconfig_body(f: &Families) -> String {
        let body = fontconfig_body(f);
        let (start, end) = (body.find("      <not_eq>").unwrap(), body.find("      </not_eq>\n").unwrap() + "      </not_eq>\n".len());
        let checks: String = ARABIC_SCRIPT_RANGES
            .iter()
            .flat_map(|range| range.clone())
            .map(|cp| format!("        <contains><name>charset</name><charset><int>0x{cp:04x}</int></charset></contains>\n"))
            .collect();
        format!("{}      <or>\n{checks}      </or>\n{}", &body[..start], &body[end..])
    }

    #[test]
    fn the_fontconfig_rules_never_nest_deep_enough_to_crash_a_browser() {
        // Fontconfig nests the operands of one operator inside each other,
        // so their number is the depth it recurses to.
        for f in [families(), Families { fallback: (0..40).map(|i| format!("Fallback {i}")).collect(), ..families() }] {
            let body = fontconfig_body(&f);
            for operator in ["or", "and", "plus", "minus", "times", "contains", "not_contains", "eq", "not_eq"] {
                assert!(body.matches(&format!("<{operator}>")).count() <= 1, "{operator} is repeated");
            }
            assert!(body.contains("<range><int>0x0600</int><int>0x06ff</int></range>"));
            assert!(body.len() < 16 * 1024, "{} bytes", body.len());
        }
        assert!(nested_fontconfig_body(&families()).matches("<contains>").count() > 1000);
    }

    #[test]
    fn the_next_start_replaces_the_rules_that_crashed_browsers() {
        let root = tempfile::tempdir().unwrap();
        let env = ApplyEnv::under(root.path());
        let gs = FakeGs::default();
        let f = families();
        let targets = Targets { browsers: true, ..Targets::default() };
        apply(&f, targets, &env, &gs).unwrap();

        let old = nested_fontconfig_body(&f);
        let path = env.config.join(FONTCONFIG_REL);
        std::fs::write(&path, &old).unwrap();
        let mut record = load(&env.record).unwrap().expect("record");
        record.before.iter_mut().find(|b| b.target == FONTCONFIG_REL).unwrap().written = Some(Disk::Text(&old).tag());
        save_record(&env, &record).unwrap();

        let report = apply(&f, targets, &env, &gs).unwrap();
        assert_eq!(std::fs::read_to_string(&path).unwrap(), fontconfig_body(&f));
        assert!(report.kept.is_empty(), "{report:?}");
        restore(&env, &gs).unwrap();
        assert!(!path.exists(), "still Mandara's to take away");
    }

    fn build_minimal_ttf(family: &str, ranges: &[(u16, u16)], fixed_pitch: bool) -> Vec<u8> {
        let mut tables: Vec<([u8; 4], Vec<u8>)> = Vec::new();

        // OS/2 (78 bytes)
        let mut os2 = vec![0u8; 78];
        os2[0..2].copy_from_slice(&1u16.to_be_bytes());
        os2[4..6].copy_from_slice(&400u16.to_be_bytes()); // usWeightClass
        os2[6..8].copy_from_slice(&5u16.to_be_bytes()); // usWidthClass
        os2[64..66].copy_from_slice(&0x0020u16.to_be_bytes()); // firstChar
        os2[66..68].copy_from_slice(&0xFFFFu16.to_be_bytes()); // lastChar
        tables.push((*b"OS/2", os2));

        // cmap format 4 (Platform 3, Encoding 1)
        let seg_count = ranges.len() + 1;
        let seg_bytes = seg_count * 2;
        let search_range = (1usize << (seg_count.ilog2() as usize)) * 2;
        let entry_selector = seg_count.ilog2() as u16;
        let range_shift = ((seg_count * 2) - search_range) as u16;

        let mut fmt4 = Vec::new();
        fmt4.extend_from_slice(&4u16.to_be_bytes()); // format
        let fmt4_len = (16 + seg_bytes * 4) as u16;
        fmt4.extend_from_slice(&fmt4_len.to_be_bytes());
        fmt4.extend_from_slice(&0u16.to_be_bytes()); // language
        fmt4.extend_from_slice(&((seg_count * 2) as u16).to_be_bytes());
        fmt4.extend_from_slice(&(search_range as u16).to_be_bytes());
        fmt4.extend_from_slice(&entry_selector.to_be_bytes());
        fmt4.extend_from_slice(&range_shift.to_be_bytes());
        for &(_, end) in ranges {
            fmt4.extend_from_slice(&end.to_be_bytes());
        }
        fmt4.extend_from_slice(&0xFFFFu16.to_be_bytes());
        fmt4.extend_from_slice(&0u16.to_be_bytes()); // reservedPad
        for &(start, _) in ranges {
            fmt4.extend_from_slice(&start.to_be_bytes());
        }
        fmt4.extend_from_slice(&0xFFFFu16.to_be_bytes());
        let mut next_gid = 1u32;
        for &(start, end) in ranges {
            let delta = (next_gid as i32 - i32::from(start)) as i16;
            fmt4.extend_from_slice(&delta.to_be_bytes());
            next_gid += (u32::from(end) - u32::from(start)) + 1;
        }
        fmt4.extend_from_slice(&1i16.to_be_bytes());
        for _ in 0..seg_count {
            fmt4.extend_from_slice(&0u16.to_be_bytes());
        }
        let num_glyphs = u16::try_from(next_gid).expect("minimal TTF glyph count fits u16");

        let mut cmap = Vec::new();
        cmap.extend_from_slice(&0u16.to_be_bytes()); // version
        cmap.extend_from_slice(&1u16.to_be_bytes()); // numTables
        cmap.extend_from_slice(&3u16.to_be_bytes()); // platformID: Windows
        cmap.extend_from_slice(&1u16.to_be_bytes()); // encodingID: Unicode BMP
        cmap.extend_from_slice(&12u32.to_be_bytes()); // offset
        cmap.extend_from_slice(&fmt4);
        tables.push((*b"cmap", cmap));

        // glyf (4 bytes empty glyph data)
        tables.push((*b"glyf", vec![0u8; 4]));

        // head (54 bytes)
        let mut head = vec![0u8; 54];
        head[0..4].copy_from_slice(&0x0001_0000u32.to_be_bytes());
        head[12..16].copy_from_slice(&0x5F0F_3CF5u32.to_be_bytes()); // magicNumber
        head[18..20].copy_from_slice(&1000u16.to_be_bytes()); // unitsPerEm
        head[40..42].copy_from_slice(&1000i16.to_be_bytes()); // xMax
        head[42..44].copy_from_slice(&1000i16.to_be_bytes()); // yMax
        tables.push((*b"head", head));

        // hhea (36 bytes)
        let mut hhea = vec![0u8; 36];
        hhea[0..4].copy_from_slice(&0x0001_0000u32.to_be_bytes());
        hhea[4..6].copy_from_slice(&800i16.to_be_bytes());
        hhea[6..8].copy_from_slice(&(-200i16).to_be_bytes());
        hhea[34..36].copy_from_slice(&num_glyphs.to_be_bytes()); // numberOfHMetrics
        tables.push((*b"hhea", hhea));

        // hmtx (`num_glyphs` * 4 bytes)
        let mut hmtx = Vec::with_capacity(usize::from(num_glyphs) * 4);
        for _ in 0..num_glyphs {
            hmtx.extend_from_slice(&500u16.to_be_bytes());
            hmtx.extend_from_slice(&0i16.to_be_bytes());
        }
        tables.push((*b"hmtx", hmtx));

        // loca (short format: `num_glyphs + 1` zero u16 offsets for empty glyphs)
        tables.push((*b"loca", vec![0u8; (usize::from(num_glyphs) + 1) * 2]));

        // maxp (32 bytes v1.0)
        let mut maxp = vec![0u8; 32];
        maxp[0..4].copy_from_slice(&0x0001_0000u32.to_be_bytes());
        maxp[4..6].copy_from_slice(&num_glyphs.to_be_bytes()); // numGlyphs
        tables.push((*b"maxp", maxp));

        // name (NameID 1, 2, 4, 6 in UTF-16BE)
        let records = [(1u16, family), (2, "Regular"), (4, family), (6, family)];
        let mut strings = Vec::new();
        let mut recs = Vec::new();
        for (id, val) in records {
            let off = strings.len() as u16;
            for code in val.encode_utf16() {
                strings.extend_from_slice(&code.to_be_bytes());
            }
            let len = (strings.len() as u16) - off;
            recs.push((id, len, off));
        }
        let mut name = Vec::new();
        name.extend_from_slice(&0u16.to_be_bytes()); // format
        name.extend_from_slice(&(recs.len() as u16).to_be_bytes());
        name.extend_from_slice(&((6 + recs.len() * 12) as u16).to_be_bytes());
        for (id, len, off) in recs {
            name.extend_from_slice(&3u16.to_be_bytes()); // platformID
            name.extend_from_slice(&1u16.to_be_bytes()); // encodingID
            name.extend_from_slice(&0x0409u16.to_be_bytes()); // en-US
            name.extend_from_slice(&id.to_be_bytes());
            name.extend_from_slice(&len.to_be_bytes());
            name.extend_from_slice(&off.to_be_bytes());
        }
        name.extend_from_slice(&strings);
        tables.push((*b"name", name));

        // post (32 bytes v3.0)
        let mut post = vec![0u8; 32];
        post[0..4].copy_from_slice(&0x0003_0000u32.to_be_bytes());
        post[12..16].copy_from_slice(&(if fixed_pitch { 1u32 } else { 0u32 }).to_be_bytes());
        tables.push((*b"post", post));

        tables.sort_by_key(|(tag, _)| *tag);
        let num_tables = tables.len() as u16;
        let entry_sel = num_tables.ilog2() as u16;
        let search_r = (1u16 << entry_sel) * 16;
        let range_s = num_tables * 16 - search_r;

        let mut sfnt = Vec::new();
        sfnt.extend_from_slice(&0x0001_0000u32.to_be_bytes());
        sfnt.extend_from_slice(&num_tables.to_be_bytes());
        sfnt.extend_from_slice(&search_r.to_be_bytes());
        sfnt.extend_from_slice(&entry_sel.to_be_bytes());
        sfnt.extend_from_slice(&range_s.to_be_bytes());

        let header_size = 12 + tables.len() * 16;
        let mut offset = header_size;
        for (tag, data) in &tables {
            sfnt.extend_from_slice(tag);
            sfnt.extend_from_slice(&0u32.to_be_bytes());
            sfnt.extend_from_slice(&(offset as u32).to_be_bytes());
            sfnt.extend_from_slice(&(data.len() as u32).to_be_bytes());
            offset += (data.len() + 3) & !3;
        }
        for (_, data) in tables {
            sfnt.extend_from_slice(&data);
            while sfnt.len() % 4 != 0 {
                sfnt.push(0);
            }
        }
        sfnt
    }

    #[test]
    fn fontconfig_prefers_arabic_only_for_arabic_codepoints() {
        let Ok(probe) = std::process::Command::new("fc-match").arg("--version").output() else {
            return;
        };
        if !probe.status.success() {
            return;
        }

        let root = tempfile::tempdir().unwrap();
        let fonts_dir = root.path().join("fonts");
        let cache_dir = root.path().join("fc-cache");
        let home_dir = root.path().join("home");
        std::fs::create_dir_all(&fonts_dir).unwrap();
        std::fs::create_dir_all(&cache_dir).unwrap();
        std::fs::create_dir_all(&home_dir).unwrap();

        // Simulate DejaVu Sans (covers both Latin and Arabic), TestMono (Latin),
        // TestArabic (Arabic), and Amiri (explicit Arabic calligraphy).
        let dejavu = fonts_dir.join("DejaVuSans.ttf");
        let mono = fonts_dir.join("TestMono.ttf");
        let arabic = fonts_dir.join("TestArabic.ttf");
        let amiri = fonts_dir.join("Amiri.ttf");
        std::fs::write(&dejavu, build_minimal_ttf("DejaVu Sans", &[(0x0020, 0x007E), (0x0600, 0x06FF)], false)).unwrap();
        std::fs::write(&mono, build_minimal_ttf("TestMono", &[(0x0020, 0x007E)], true)).unwrap();
        std::fs::write(&arabic, build_minimal_ttf("TestArabic", &[(0x0600, 0x06FF)], false)).unwrap();
        std::fs::write(&amiri, build_minimal_ttf("Amiri", &[(0x0600, 0x06FF)], false)).unwrap();

        if let Ok(q) = std::process::Command::new("fc-query").arg("--version").output()
            && q.status.success()
        {
            let has_codepoint = |path: &Path, cp: u32| -> bool {
                let out = std::process::Command::new("fc-query").args(["--format=%{charset}", &path.display().to_string()]).output().expect("fc-query runs");
                assert!(out.status.success(), "fc-query failed for {}", path.display());
                let charset = String::from_utf8_lossy(&out.stdout);
                charset.split_whitespace().any(|tok| match tok.split_once('-') {
                    Some((lo, hi)) => u32::from_str_radix(lo, 16).ok().zip(u32::from_str_radix(hi, 16).ok()).is_some_and(|(a, b)| (a..=b).contains(&cp)),
                    None => u32::from_str_radix(tok, 16).ok() == Some(cp),
                })
            };
            assert!(has_codepoint(&dejavu, 0x0041) && has_codepoint(&dejavu, 0x0627), "DejaVu Sans fixture must cover both Latin and Arabic");
            assert!(has_codepoint(&mono, 0x0041) && !has_codepoint(&mono, 0x0627));
            assert!(has_codepoint(&arabic, 0x0627) && !has_codepoint(&arabic, 0x0041));
            assert!(has_codepoint(&amiri, 0x0627));
        }

        let f = Families {
            ui: "DejaVu Sans".into(),
            display: "DejaVu Sans".into(),
            mono: "TestMono".into(),
            arabic: "TestArabic".into(),
            fallback: Vec::new(),
        };
        let rules_path = root.path().join("mandara.conf");
        std::fs::write(&rules_path, fontconfig_body(&f)).unwrap();

        let fc_conf = root.path().join("fonts.conf");
        std::fs::write(
            &fc_conf,
            format!(
                "<?xml version=\"1.0\"?>\n\
                 <!DOCTYPE fontconfig SYSTEM \"urn:fontconfig:fonts.dtd\">\n\
                 <fontconfig>\n\
                   <dir>{}</dir>\n\
                   <cachedir>{}</cachedir>\n\
                   <include>{}</include>\n\
                 </fontconfig>\n",
                fonts_dir.display(),
                cache_dir.display(),
                rules_path.display(),
            ),
        )
        .unwrap();

        let fc_match = |pat: &str| -> String {
            let out = std::process::Command::new("fc-match")
                .env("FONTCONFIG_FILE", &fc_conf)
                .env("HOME", &home_dir)
                .args(["-f", "%{family}", pat])
                .output()
                .expect("fc-match runs");
            assert!(out.status.success(), "fc-match failed for {pat}: {}", String::from_utf8_lossy(&out.stderr));
            String::from_utf8_lossy(&out.stdout).trim().to_string()
        };

        // Latin UI font stays primary under en and ar locales when no Arabic codepoint is queried.
        assert_eq!(fc_match("DejaVu Sans:lang=en"), "DejaVu Sans");
        assert_eq!(fc_match("DejaVu Sans:lang=en:charset=0041"), "DejaVu Sans");
        assert_eq!(fc_match("TestMono:lang=ar"), "TestMono");
        assert_eq!(fc_match("TestMono:lang=ar:charset=0041"), "TestMono");

        // Arabic codepoints under any locale switch to the configured Arabic face even if UI covers Arabic.
        assert_eq!(fc_match("DejaVu Sans:lang=en:charset=0627"), "TestArabic");
        assert_eq!(fc_match("TestMono:lang=ar:charset=0627"), "TestArabic");
        assert_eq!(fc_match("sans-serif:lang=en:charset=0627"), "TestArabic");

        // Explicit calligraphy fonts remain unaffected.
        assert_eq!(fc_match("Amiri:lang=ar:charset=0627"), "Amiri");
    }

    #[test]
    fn fontconfig_write_error_does_not_skip_later_targets() {
        let root = tempfile::tempdir().unwrap();
        let env = ApplyEnv::under(root.path());
        // Block `env.config/fontconfig` by placing a regular file where its directory goes.
        std::fs::create_dir_all(&env.config).unwrap();
        std::fs::write(env.config.join("fontconfig"), b"not a directory").unwrap();
        let gs = FakeGs::default();
        let targets = Targets { fontconfig: true, gtk: true, qt: false, kde: false, browsers: false };
        assert!(apply(&families(), targets, &env, &gs).is_err(), "failed fontconfig target is still reported");
        assert!(env.config.join("gtk-3.0/settings.ini").exists(), "GTK still updated despite fontconfig failure");
        assert!(env.config.join("gtk-4.0/settings.ini").exists(), "GTK4 still updated despite fontconfig failure");
    }

    #[test]
    fn unresolved_flatpak_restore_returns_error_and_preserves_record() {
        let root = tempfile::tempdir().unwrap();
        let flatpak = root.path().join("var-app");
        std::fs::create_dir_all(flatpak.join("app.example.App/config")).unwrap();
        let mut env = ApplyEnv::under(root.path());
        env.flatpak_apps = Some(flatpak.clone());
        let gs = FakeGs::default();
        let targets = Targets { fontconfig: true, gtk: false, qt: false, kde: false, browsers: false };
        apply(&families(), targets, &env, &gs).unwrap();
        let fp_conf = flatpak.join("app.example.App/config").join(FONTCONFIG_REL);
        assert!(fp_conf.exists());

        env.flatpak_apps = None;
        let err = restore(&env, &gs).expect_err("unresolved flatpak target must fail restore");
        assert!(err.contains("flatpak:app.example.App"), "unexpected error: {err}");
        let rec = load(&env.record).unwrap().expect("record preserved");
        assert!(rec.before.iter().any(|b| b.target == "flatpak:app.example.App"), "flatpak entry kept in record");
        assert!(fp_conf.exists(), "file untouched while flatpak root unavailable");

        env.flatpak_apps = Some(flatpak);
        restore(&env, &gs).unwrap();
        assert!(!fp_conf.exists(), "once root returns, restore removes the drop-in cleanly");
    }

    #[test]
    fn selective_restore_in_apply_persists_partial_progress_on_error() {
        let root = tempfile::tempdir().unwrap();
        let flatpak = root.path().join("var-app");
        std::fs::create_dir_all(flatpak.join("app.example.App/config")).unwrap();
        let mut env = ApplyEnv::under(root.path());
        env.flatpak_apps = Some(flatpak.clone());
        let gs = FakeGs::default();
        let targets = Targets { fontconfig: true, gtk: true, qt: false, kde: false, browsers: false };
        apply(&families(), targets, &env, &gs).unwrap();
        let fp_conf = flatpak.join("app.example.App/config").join(FONTCONFIG_REL);
        let user_conf = env.config.join(FONTCONFIG_REL);
        assert!(fp_conf.exists() && user_conf.exists());

        // Turn off fontconfig while its flatpak root is gone: the local user drop-in restores,
        // flatpak fails, and the saved record must keep only the unresolved entries plus GTK.
        env.flatpak_apps = None;
        let next_targets = Targets { fontconfig: false, gtk: true, qt: false, kde: false, browsers: false };
        let err = apply(&families(), next_targets, &env, &gs).expect_err("unresolved flatpak must abort apply");
        assert!(err.contains("flatpak:app.example.App"), "unexpected error: {err}");
        assert!(!user_conf.exists(), "user drop-in restored and dropped from record");
        let rec = load(&env.record).unwrap().expect("record preserved");
        assert!(rec.before.iter().any(|b| b.target == "flatpak:app.example.App"), "unresolved flatpak kept");
        assert!(rec.before.iter().all(|b| b.target == "flatpak:app.example.App" || b.group == "gtk"), "resolved fontconfig entry removed: {:?}", rec.before);
        assert!(rec.families.is_some(), "ownership families kept for retry");
    }

    #[test]
    fn failed_fontconfig_write_does_not_leave_phantom_record_and_stale_phantoms_self_heal() {
        let root = tempfile::tempdir().unwrap();
        let env = ApplyEnv::under(root.path());
        std::fs::create_dir_all(&env.config).unwrap();
        // Regular file blocks fontconfig directory creation without affecting GTK.
        std::fs::write(env.config.join("fontconfig"), b"blocker").unwrap();
        let gs = FakeGs::default();
        let targets = Targets { fontconfig: true, gtk: true, qt: false, kde: false, browsers: false };
        assert!(apply(&families(), targets, &env, &gs).is_err());

        let rec = load(&env.record).unwrap().expect("gtk entries persisted");
        assert!(
            !rec.before.iter().any(|b| b.target == FONTCONFIG_REL),
            "failed fontconfig write must not leave a phantom entry: {:?}",
            rec.before
        );
        assert!(rec.before.iter().any(|b| b.group == "gtk"));

        // Seed an old-style phantom record (created=true, written=None, file absent on disk):
        // active() reports false and restore() deletes the stale record file cleanly.
        let phantom_env = ApplyEnv::under(&root.path().join("phantom"));
        std::fs::create_dir_all(&phantom_env.config).unwrap();
        save_record(
            &phantom_env,
            &Record {
                tx_id: 0,
                families: Some(families()),
                before: vec![Before {
                    target: FONTCONFIG_REL.into(),
                    group: "fontconfig".into(),
                    value: None,
                    created: true,
                    written: None,
                    pending_written: None,
                }],
            },
        )
        .unwrap();
        assert!(!active(&phantom_env), "stale phantom entry must not report active");
        restore(&phantom_env, &gs).unwrap();
        assert!(!phantom_env.record.exists(), "stale phantom record file removed on restore");
    }

    #[test]
    fn non_root_read_only_dropin_and_writable_check_work_unprivileged() {
        use std::os::unix::fs::PermissionsExt as _;

        let root = tempfile::tempdir().unwrap();
        let env = ApplyEnv::under(root.path());
        let dropin = env.config.join(FONTCONFIG_REL);
        std::fs::create_dir_all(dropin.parent().unwrap()).unwrap();
        std::fs::write(&dropin, "<fontconfig/>").unwrap();
        std::fs::set_permissions(&dropin, std::fs::Permissions::from_mode(0o444)).unwrap();

        assert_eq!(fontconfig_access(&env), FontconfigAccess::Writable);
        let gs = FakeGs::default();
        let targets = Targets { fontconfig: true, ..Targets::default() };
        apply(&families(), targets, &env, &gs).unwrap();
        let written = std::fs::read_to_string(&dropin).unwrap();
        assert!(written.contains(FONTCONFIG_MARKER));

        restore(&env, &gs).unwrap();
        assert_eq!(std::fs::read_to_string(&dropin).unwrap(), "<fontconfig/>");
    }

    #[test]
    fn fontconfig_access_and_action_needed_cover_root_owned_and_non_root_cases() {
        use std::os::unix::fs::{PermissionsExt as _, symlink};

        let root = tempfile::tempdir().unwrap();
        let env = ApplyEnv::under(root.path());
        let fc_dir = env.config.join("fontconfig");
        let conf_d = fc_dir.join("conf.d");
        std::fs::create_dir_all(&fc_dir).unwrap();

        // Simulate `fontconfig` owned by root (uid=0) while unprivileged user is euid=1000,
        // and `conf.d` not yet present: access reports the blocking directory.
        assert_eq!(
            fontconfig_access_with(&env.config, 1000, |_| true),
            FontconfigAccess::Writable
        );
        assert!(matches!(
            fontconfig_access_with(&env.config, 1000, |p| p != fc_dir),
            FontconfigAccess::NotWritable { path, .. } if path == fc_dir
        ));
        assert_eq!(
            classify_blocked_owner(&fc_dir, 0, false, "permission denied"),
            FontconfigAccess::OwnedByRoot { path: fc_dir.clone() }
        );
        assert_eq!(
            classify_blocked_owner(&fc_dir, 1000, false, "permission denied"),
            FontconfigAccess::NotWritable { path: fc_dir.clone(), reason: "permission denied".into() }
        );

        // Even if `fontconfig` itself isn't writable, a user-writable `conf.d` is Writable.
        std::fs::create_dir_all(&conf_d).unwrap();
        assert_eq!(
            fontconfig_access_with(&env.config, 1000, |p| p == conf_d),
            FontconfigAccess::Writable
        );

        // Real unprivileged non-writable `conf.d` (0o555 owned by current user): classified as NotWritable
        // and drives `fontconfig_action_needed` for both Apply and Restore, except when disk already matches.
        let dropin = conf_d.join("50-mandara-fonts.conf");
        std::fs::write(&dropin, fontconfig_body(&families())).unwrap();
        std::fs::set_permissions(&conf_d, std::fs::Permissions::from_mode(0o555)).unwrap();

        let mut cfg = mandara_config::ShellConfig::default();
        cfg.typography.ui_font = families().ui;
        cfg.typography.display_font = families().display;
        cfg.typography.arabic_font = families().arabic;
        cfg.typography.mono_font = families().mono;
        cfg.typography.sync.enabled = true;
        cfg.typography.sync.fontconfig = true;

        // If `euid != 0`, `conf.d` at 0o555 cannot be written -> Restore needed when sync is off;
        // Apply NOT needed when on-disk already matches desired body!
        let euid = unsafe { libc::geteuid() };
        if euid != 0 {
            assert_eq!(fontconfig_action_needed(&cfg, &env), None, "matching drop-in needs no elevation");

            cfg.typography.ui_font = "Cairo".into();
            let notice = fontconfig_action_needed(&cfg, &env).expect("mismatched unwritable drop-in needs action");
            assert_eq!(notice.need, FontconfigNeed::Apply);

            cfg.typography.sync.enabled = false;
            let notice = fontconfig_action_needed(&cfg, &env).expect("Mandara drop-in in unwritable dir needs restore");
            assert_eq!(notice.need, FontconfigNeed::Restore);
        }

        // Restore permissions so tempdir cleanup succeeds, then verify symlink protection.
        std::fs::set_permissions(&conf_d, std::fs::Permissions::from_mode(0o755)).unwrap();
        let outside = root.path().join("outside");
        std::fs::create_dir_all(&outside).unwrap();
        let link_env = ApplyEnv::under(&root.path().join("symlinked"));
        std::fs::create_dir_all(&link_env.config).unwrap();
        symlink(&outside, link_env.config.join("fontconfig")).unwrap();
        assert!(matches!(fontconfig_access(&link_env), FontconfigAccess::NotWritable { .. }));
    }

    #[test]
    fn fonts_admin_parses_validates_applies_and_restores_safely() {
        use std::os::unix::fs::{MetadataExt as _, PermissionsExt as _, symlink};

        assert!(admin::Action::parse(&[]).is_err());
        assert!(admin::Action::parse(&["apply".into(), "--ui".into(), "Inter".into()]).is_err());
        assert!(admin::Action::parse(&["apply".into(), "--ui".into(), "".into(), "--display".into(), "Inter".into(), "--mono".into(), "JetBrains Mono".into()]).is_err());
        assert!(admin::Action::parse(&["restore".into(), "--config-dir".into(), "../etc".into()]).is_err());

        let args = [
            "apply",
            "--ui",
            "Inter",
            "--display",
            "Alexandria",
            "--arabic",
            "Alexandria",
            "--mono",
            "CaskaydiaCove Nerd Font Mono",
            "--config-dir",
            "/home/u/.config",
        ]
        .map(String::from);
        let parsed = admin::Action::parse(&args).unwrap();
        assert_eq!(
            parsed,
            admin::Action::Apply {
                families: families(),
                config_dir: Some(PathBuf::from("/home/u/.config")),
            }
        );

        let root = tempfile::tempdir().unwrap();
        let home = root.path().join("home");
        let cfg_dir = home.join(".config");
        let fc_dir = cfg_dir.join("fontconfig");
        std::fs::create_dir_all(&fc_dir).unwrap();
        let custom_fonts = fc_dir.join("fonts.conf");
        std::fs::write(&custom_fonts, "<fontconfig><!-- user custom --></fontconfig>").unwrap();

        let invoker = admin::Invoker {
            uid: unsafe { libc::geteuid() },
            gid: unsafe { libc::getegid() },
            home: home.clone(),
        };

        // 1) Admin apply creates `conf.d` and `50-mandara-fonts.conf` with 0644 without touching `fonts.conf`.
        admin::apply_for_invoker(&invoker, Some(&cfg_dir), &families()).unwrap();
        let dropin = fc_dir.join("conf.d/50-mandara-fonts.conf");
        assert!(dropin.is_file());
        assert_eq!(std::fs::metadata(&dropin).unwrap().permissions().mode() & 0o777, 0o644);
        assert_eq!(std::fs::read_to_string(&custom_fonts).unwrap(), "<fontconfig><!-- user custom --></fontconfig>");

        // Unprivileged reconcile adopts the Mandara-marked drop-in without overwriting and tracks it cleanly.
        let env = ApplyEnv { config: cfg_dir.clone(), record: home.join("font-sync.json"), flatpak_apps: None };
        let gs = FakeGs::default();
        let targets = Targets { fontconfig: true, ..Targets::default() };
        let report = apply(&families(), targets, &env, &gs).unwrap();
        assert!(report.changed.is_empty(), "already written by admin helper");
        assert!(active(&env));

        // 2) Outside home config dir is rejected.
        let outside = root.path().join("outside");
        std::fs::create_dir_all(&outside).unwrap();
        assert!(admin::apply_for_invoker(&invoker, Some(&outside), &families()).is_err());

        // 3) Symlinked `conf.d` is rejected.
        let sym_home = root.path().join("sym_home");
        std::fs::create_dir_all(sym_home.join(".config/fontconfig")).unwrap();
        symlink(&outside, sym_home.join(".config/fontconfig/conf.d")).unwrap();
        let sym_invoker = admin::Invoker { uid: invoker.uid, gid: invoker.gid, home: sym_home.clone() };
        assert!(admin::apply_for_invoker(&sym_invoker, Some(&sym_home.join(".config")), &families()).is_err());

        // 4) Non-Mandara `50-mandara-fonts.conf` is never removed by `restore_for_invoker` or clobbered by `apply_for_invoker`.
        std::fs::write(&dropin, "<fontconfig><!-- hand written --></fontconfig>").unwrap();
        assert!(admin::restore_for_invoker(&invoker, Some(&cfg_dir)).is_err());
        assert!(admin::apply_for_invoker(&invoker, Some(&cfg_dir), &families()).is_err());
        assert_eq!(std::fs::read_to_string(&dropin).unwrap(), "<fontconfig><!-- hand written --></fontconfig>");
        std::fs::remove_file(&dropin).unwrap();

        // 5) Mandara-marked drop-in restores cleanly and removes empty `conf.d`.
        admin::apply_for_invoker(&invoker, Some(&cfg_dir), &families()).unwrap();
        admin::restore_for_invoker(&invoker, Some(&cfg_dir)).unwrap();
        assert!(!dropin.exists());
        assert!(!fc_dir.join("conf.d").exists());
        assert_eq!(std::fs::metadata(&fc_dir).unwrap().uid(), invoker.uid);
    }

    #[test]
    fn legacy_pending_restore_flatpak_errors_journal_replay_and_admin_record_fidelity() {
        use std::os::unix::fs::{PermissionsExt as _, symlink};

        // 1) Legacy `written: None` pending entry restores unedited legacy XML body, keeps user edits.
        let root = tempfile::tempdir().unwrap();
        let legacy_env = ApplyEnv::under(&root.path().join("legacy"));
        let dropin = legacy_env.config.join(FONTCONFIG_REL);
        std::fs::create_dir_all(dropin.parent().unwrap()).unwrap();
        let f = families();
        std::fs::write(&dropin, legacy_fontconfig_body(&f)).unwrap();
        save_record(
            &legacy_env,
            &Record {
                tx_id: 1,
                families: Some(f.clone()),
                before: vec![Before {
                    target: FONTCONFIG_REL.into(),
                    group: "fontconfig".into(),
                    value: Some("<fontconfig><!-- original --></fontconfig>".into()),
                    created: false,
                    written: None,
                    pending_written: None,
                }],
            },
        )
        .unwrap();
        let gs = FakeGs::default();
        restore(&legacy_env, &gs).unwrap();
        assert_eq!(std::fs::read_to_string(&dropin).unwrap(), "<fontconfig><!-- original --></fontconfig>");

        // 2) Unreadable Flatpak apps root is reported without halting host or available targets.
        let fp_root = root.path().join("flatpak-blocked");
        std::fs::write(&fp_root, b"not a dir").unwrap();
        let mut fp_env = ApplyEnv::under(&root.path().join("fp-err"));
        fp_env.flatpak_apps = Some(fp_root);
        let err = apply(&f, Targets { fontconfig: true, gtk: true, ..Targets::default() }, &fp_env, &gs).unwrap_err();
        assert!(!err.is_empty());
        assert!(fp_env.config.join(FONTCONFIG_REL).exists());
        assert!(fp_env.config.join("gtk-3.0/settings.ini").exists());

        // 3) Journal stores compact digests, replays an interrupted Flatpak apply cleanly,
        // and skips any damaged line instead of hiding later entries.
        let j_env = ApplyEnv::under(&root.path().join("journal"));
        std::fs::create_dir_all(j_env.record.parent().unwrap()).unwrap();
        let j_base = Record { tx_id: 2, families: Some(f.clone()), before: Vec::new() };
        save_record(&j_env, &j_base).unwrap();
        let mut j = RecordJournal::open(&j_env.record, 3, &j_base).unwrap();
        let body = fontconfig_body(&f);
        let digest = digest_tag(&body);
        assert!(digest.len() < 80);
        j.append(JournalOp::Remember {
            before: Before { target: "flatpak:org.test.One".into(), group: "fontconfig".into(), value: None, created: true, written: None, pending_written: None },
        })
        .unwrap();
        j.append(JournalOp::Written { target: "flatpak:org.test.One".into(), written: digest }).unwrap();
        j.append(JournalOp::Remember {
            before: Before { target: "flatpak:org.test.Skip".into(), group: "fontconfig".into(), value: None, created: true, written: None, pending_written: None },
        })
        .unwrap();
        j.append(JournalOp::Forget { target: "flatpak:org.test.Skip".into() }).unwrap();
        drop(j);
        let j_path = RecordJournal::path_for(&j_env.record);
        let existing_journal = std::fs::read_to_string(&j_path).unwrap();
        let tail_line = serde_json::to_string(&JournalLine {
            generation: 3,
            op: JournalOp::Remember {
                before: Before { target: "flatpak:org.test.AfterTorn".into(), group: "fontconfig".into(), value: None, created: true, written: None, pending_written: None },
            },
        })
        .unwrap();
        std::fs::write(&j_path, format!("{existing_journal}{{\"generation\":3,\"op\":\"Remember\"\n{tail_line}\n")).unwrap();
        let replayed = load_with_journal(&j_env.record).unwrap().expect("journal replayed");
        assert_eq!(replayed.before.len(), 2);
        assert_eq!(replayed.before[0].target, "flatpak:org.test.One");
        assert!(replayed.before[0].written.as_deref().is_some_and(|w| w.starts_with(DIGEST_PREFIX)));
        assert_eq!(replayed.before[1].target, "flatpak:org.test.AfterTorn");

        // 4) Inaccessible target keeps pending ownership in cleanup_phantom_entries;
        // unreadable Flatpak drop-in is reported and never treated as absent.
        let perm_env = ApplyEnv::under(&root.path().join("perm"));
        let priv_dir = perm_env.config.join("fontconfig/conf.d");
        std::fs::create_dir_all(&priv_dir).unwrap();
        std::fs::write(priv_dir.join("50-mandara-fonts.conf"), &body).unwrap();
        if unsafe { libc::geteuid() } != 0 {
            std::fs::set_permissions(perm_env.config.join("fontconfig"), std::fs::Permissions::from_mode(0o000)).unwrap();
            let mut rec = Record {
                tx_id: 1,
                families: Some(f.clone()),
                before: vec![Before { target: FONTCONFIG_REL.into(), group: "fontconfig".into(), value: None, created: true, written: None, pending_written: None }],
            };
            assert!(!cleanup_phantom_entries(&perm_env, &mut rec));
            assert_eq!(rec.before.len(), 1);
            std::fs::set_permissions(perm_env.config.join("fontconfig"), std::fs::Permissions::from_mode(0o755)).unwrap();

            // Unreadable Flatpak app drop-in + unreadable app dir are both surfaced cleanly.
            let fp_perm_root = root.path().join("fp-perm-apps");
            let blocked_app_dir = fp_perm_root.join("org.test.BlockedDir");
            let unreadable_dropin_app = fp_perm_root.join("org.test.Unreadable");
            std::fs::create_dir_all(blocked_app_dir.join("config")).unwrap();
            std::fs::create_dir_all(unreadable_dropin_app.join("config/fontconfig/conf.d")).unwrap();
            let unreadable_file = unreadable_dropin_app.join("config").join(FONTCONFIG_REL);
            std::fs::write(&unreadable_file, "<fontconfig><!-- custom unreadable --></fontconfig>").unwrap();
            std::fs::set_permissions(&unreadable_file, std::fs::Permissions::from_mode(0o000)).unwrap();
            std::fs::set_permissions(&blocked_app_dir, std::fs::Permissions::from_mode(0o000)).unwrap();
            let mut fp_perm_env = ApplyEnv::under(&root.path().join("fp-perm-host"));
            fp_perm_env.flatpak_apps = Some(fp_perm_root);
            let fp_err = apply(&f, Targets { fontconfig: true, ..Targets::default() }, &fp_perm_env, &gs).unwrap_err();
            assert!(!fp_err.is_empty());
            std::fs::set_permissions(&unreadable_file, std::fs::Permissions::from_mode(0o644)).unwrap();
            std::fs::set_permissions(&blocked_app_dir, std::fs::Permissions::from_mode(0o755)).unwrap();
            assert_eq!(std::fs::read_to_string(&unreadable_file).unwrap(), "<fontconfig><!-- custom unreadable --></fontconfig>");
        }

        // 4b) Ownership records exceeding `MAX_TEXT_FILE_BYTES` are refused before mutating targets.
        let big_fp_root = root.path().join("fp-oversize-apps");
        let big_app = big_fp_root.join("org.test.Oversize");
        std::fs::create_dir_all(big_app.join("config/fontconfig/conf.d")).unwrap();
        let big_dropin = big_app.join("config").join(FONTCONFIG_REL);
        // Oversized within a single valid UTF-8 file (> MAX_TEXT_FILE_BYTES) triggers size limit before overwriting.
        let big_text = format!("<fontconfig>{}</fontconfig>", "a".repeat(MAX_TEXT_FILE_BYTES as usize + 64));
        std::fs::write(&big_dropin, &big_text).unwrap();
        let mut big_env = ApplyEnv::under(&root.path().join("fp-oversize-host"));
        big_env.flatpak_apps = Some(big_fp_root);
        let big_err = apply(&f, Targets { fontconfig: true, ..Targets::default() }, &big_env, &gs).unwrap_err();
        assert!(big_err.contains("maximum size"), "{big_err}");
        assert!(load_with_journal(&big_env.record).unwrap().is_some(), "host record must stay readable");
        assert_eq!(std::fs::read_to_string(&big_dropin).unwrap().len(), big_text.len());

        // 5) Admin restore & apply honor `<cfg>/mandara/generated/font-sync.json`:
        // preserve external edits even with marker, keep original across admin updates,
        // and reject elevated Restore notice for known external edits.
        let home = root.path().join("home-rec");
        let cfg_dir = home.join(".config");
        let rec_dir = cfg_dir.join("mandara/generated");
        std::fs::create_dir_all(&rec_dir).unwrap();
        let invoker = admin::Invoker { uid: unsafe { libc::geteuid() }, gid: unsafe { libc::getegid() }, home: home.clone() };
        let rec_env = ApplyEnv { config: cfg_dir.clone(), record: rec_dir.join(RECORD_FILE), flatpak_apps: None };
        let admin_dropin = cfg_dir.join(FONTCONFIG_REL);
        std::fs::create_dir_all(admin_dropin.parent().unwrap()).unwrap();
        std::fs::write(&admin_dropin, "<fontconfig><!-- custom --></fontconfig>").unwrap();
        apply(&f, Targets { fontconfig: true, ..Targets::default() }, &rec_env, &gs).unwrap();
        // User edit after apply (even keeping FONTCONFIG_MARKER!) is preserved by BOTH restore & apply,
        // and `fontconfig_action_needed` does not offer elevated restore when the record mismatches.
        let edited = format!("{}\n<!-- user edit -->\n", std::fs::read_to_string(&admin_dropin).unwrap());
        std::fs::write(&admin_dropin, &edited).unwrap();
        assert!(admin::restore_for_invoker(&invoker, Some(&cfg_dir)).is_err());
        assert!(admin::apply_for_invoker(&invoker, Some(&cfg_dir), &f).is_err());
        assert_eq!(std::fs::read_to_string(&admin_dropin).unwrap(), edited);
        if unsafe { libc::geteuid() } != 0 {
            let mut notice_cfg = mandara_config::ShellConfig::default();
            notice_cfg.typography.sync.enabled = false;
            std::fs::set_permissions(admin_dropin.parent().unwrap(), std::fs::Permissions::from_mode(0o555)).unwrap();
            assert_eq!(fontconfig_action_needed(&notice_cfg, &rec_env), None);
            std::fs::set_permissions(admin_dropin.parent().unwrap(), std::fs::Permissions::from_mode(0o755)).unwrap();
        }
        // Restoring the unedited body allows admin apply to transition directly to new families
        // and record them so immediate admin restore reinstates the custom original.
        std::fs::write(&admin_dropin, fontconfig_body(&f)).unwrap();
        let mut updated_f = f.clone();
        updated_f.ui = "Cairo".into();
        admin::apply_for_invoker(&invoker, Some(&cfg_dir), &updated_f).unwrap();
        assert_eq!(std::fs::read_to_string(&admin_dropin).unwrap(), fontconfig_body(&updated_f));
        let rec_after_admin = load_with_journal(&rec_env.record).unwrap().unwrap();
        assert_eq!(rec_after_admin.families, Some(updated_f.clone()));
        admin::restore_for_invoker(&invoker, Some(&cfg_dir)).unwrap();
        assert_eq!(std::fs::read_to_string(&admin_dropin).unwrap(), "<fontconfig><!-- custom --></fontconfig>");
        assert!(!rec_env.record.exists());

        // 6) Home boundary helper matches admin enforcement; symlinked drop-in is not writable.
        assert!(resolve_home_relative_components(&home, &cfg_dir).is_ok());
        assert!(resolve_home_relative_components(&home, Path::new("/opt/elsewhere")).is_err());
        let sym_cfg = root.path().join("sym-check");
        std::fs::create_dir_all(sym_cfg.join("fontconfig/conf.d")).unwrap();
        symlink(root.path().join("legacy"), sym_cfg.join("fontconfig/conf.d/50-mandara-fonts.conf")).unwrap();
        assert!(read_regular_text(&sym_cfg.join("fontconfig/conf.d/50-mandara-fonts.conf")).is_err());

        // 7) FIFO journal/record/dropin fails immediately without blocking.
        let fifo_home = root.path().join("home-fifo");
        let fifo_cfg = fifo_home.join(".config");
        let fifo_gen = fifo_cfg.join("mandara/generated");
        std::fs::create_dir_all(&fifo_gen).unwrap();
        let fifo_journal = fifo_gen.join(format!("{RECORD_FILE}.journal"));
        let fifo_c = std::ffi::CString::new(fifo_journal.as_os_str().as_encoded_bytes()).unwrap();
        assert_eq!(unsafe { libc::mkfifo(fifo_c.as_ptr(), 0o600) }, 0);
        let fifo_invoker = admin::Invoker { uid: unsafe { libc::geteuid() }, gid: unsafe { libc::getegid() }, home: fifo_home };
        let fifo_err = admin::apply_for_invoker(&fifo_invoker, Some(&fifo_cfg), &f).unwrap_err();
        assert!(fifo_err.contains("not a regular file"), "{fifo_err}");
    }

    #[test]
    fn aggregate_flatpak_budget_accounts_for_committed_written_digest() {
        let root = tempfile::tempdir().unwrap();
        let fp_root = root.path().join("fp-agg-apps");
        // Four individually valid ~1.1 MiB custom drop-ins: 3 fit inside 4 MiB, 4th exceeds once committed digest is budgeted.
        let payload = format!("<fontconfig><!-- {} --></fontconfig>", "x".repeat(1_150_000));
        assert!(u64::try_from(payload.len()).unwrap() < MAX_TEXT_FILE_BYTES);
        let apps = ["org.test.AppA", "org.test.AppB", "org.test.AppC", "org.test.AppD"];
        for app in apps {
            let dir = fp_root.join(app).join("config/fontconfig/conf.d");
            std::fs::create_dir_all(&dir).unwrap();
            std::fs::write(dir.join("50-mandara-fonts.conf"), &payload).unwrap();
        }
        let mut env = ApplyEnv::under(&root.path().join("host"));
        env.flatpak_apps = Some(fp_root.clone());
        let gs = FakeGs::default();

        let err = apply(&families(), Targets { fontconfig: true, ..Targets::default() }, &env, &gs).unwrap_err();
        assert!(err.contains("maximum size"), "{err}");

        // The overflowing 4th app's custom drop-in was NOT overwritten, and the compacted record fits within limit.
        let rec_text = std::fs::read_to_string(&env.record).unwrap();
        assert!(u64::try_from(rec_text.len()).unwrap() <= MAX_TEXT_FILE_BYTES);
        let rec = load_with_journal(&env.record).unwrap().unwrap();
        assert!(rec.before.iter().all(|b| b.written.is_some()));
        let untouched = apps
            .iter()
            .filter(|app| std::fs::read_to_string(fp_root.join(app).join("config").join(FONTCONFIG_REL)).unwrap() == payload)
            .count();
        assert!(untouched >= 1, "at least the overflowing app drop-in must remain intact");
    }

    #[test]
    fn untracked_custom_dropin_never_offers_elevation_while_absent_dropin_does() {
        use std::os::unix::fs::PermissionsExt as _;

        if unsafe { libc::geteuid() } == 0 {
            return;
        }
        let root = tempfile::tempdir().unwrap();
        let env = ApplyEnv::under(root.path());
        let conf_d = env.config.join("fontconfig/conf.d");
        std::fs::create_dir_all(&conf_d).unwrap();
        let mut cfg = mandara_config::ShellConfig::default();
        cfg.typography.sync.enabled = true;
        cfg.typography.sync.fontconfig = true;

        // Absent drop-in in unwritable directory: Apply banner is offered.
        std::fs::set_permissions(&conf_d, std::fs::Permissions::from_mode(0o555)).unwrap();
        let absent_notice = fontconfig_action_needed(&cfg, &env).unwrap();
        assert_eq!(absent_notice.need, FontconfigNeed::Apply);
        assert!(matches!(absent_notice.access, FontconfigAccess::NotWritable { .. }));

        // Untracked custom drop-in (no record, no FONTCONFIG_MARKER): PreservedCustom, not elevation.
        std::fs::set_permissions(&conf_d, std::fs::Permissions::from_mode(0o755)).unwrap();
        std::fs::write(conf_d.join("50-mandara-fonts.conf"), "<fontconfig><!-- hand-written --></fontconfig>").unwrap();
        std::fs::set_permissions(&conf_d, std::fs::Permissions::from_mode(0o555)).unwrap();
        let custom_notice = fontconfig_action_needed(&cfg, &env).unwrap();
        assert_eq!(custom_notice.need, FontconfigNeed::Apply);
        assert!(matches!(custom_notice.access, FontconfigAccess::PreservedCustom { .. }));
        std::fs::set_permissions(&conf_d, std::fs::Permissions::from_mode(0o755)).unwrap();
    }

    #[test]
    fn admin_retry_promotes_staged_digest_and_preserves_other_target_families() {
        let root = tempfile::tempdir().unwrap();
        let home = root.path().join("home-stage");
        let cfg_dir = home.join(".config");
        let gen_dir = cfg_dir.join("mandara/generated");
        std::fs::create_dir_all(&gen_dir).unwrap();
        let invoker = admin::Invoker { uid: unsafe { libc::geteuid() }, gid: unsafe { libc::getegid() }, home };
        let env = ApplyEnv { config: cfg_dir.clone(), record: gen_dir.join(RECORD_FILE), flatpak_apps: None };

        // 1) Interrupted elevated update `A -> B` where disk holds `B`, retrying for `C`:
        // `stage_fontconfig_before` promotes `B` into `written` before staging `pending_written = C`.
        let mut f_a = families();
        f_a.ui = "Inter".into();
        let mut f_b = families();
        f_b.ui = "Cantarell".into();
        let mut f_c = families();
        f_c.ui = "Cairo".into();
        let body_b = fontconfig_body(&f_b);
        let dig_a = digest_tag(&fontconfig_body(&f_a));
        let dig_b = digest_tag(&body_b);
        let dig_c = digest_tag(&fontconfig_body(&f_c));
        let mut rec_stage = Record {
            tx_id: 1,
            families: Some(f_a.clone()),
            before: vec![Before {
                target: FONTCONFIG_REL.into(),
                group: "fontconfig".into(),
                value: Some("<fontconfig><!-- custom --></fontconfig>".into()),
                created: false,
                written: Some(dig_a),
                pending_written: Some(dig_b.clone()),
            }],
        };
        admin::stage_fontconfig_before(&mut rec_stage, Some(Disk::Text(&body_b)), &dig_c);
        assert_eq!(rec_stage.before[0].written.as_deref(), Some(dig_b.as_str()));
        assert_eq!(rec_stage.before[0].pending_written.as_deref(), Some(dig_c.as_str()));
        assert_eq!(rec_stage.before[0].value.as_deref(), Some("<fontconfig><!-- custom --></fontconfig>"));

        // 2) Elevated apply does not clobber `record.families` needed by pending GTK target (`written: None`).
        let gs = FakeGs::default();
        gs.0.borrow_mut().insert("font-name".into(), "Adwaita Sans 11".into());
        let dropin = cfg_dir.join(FONTCONFIG_REL);
        std::fs::create_dir_all(dropin.parent().unwrap()).unwrap();
        std::fs::write(&dropin, "<fontconfig><!-- custom --></fontconfig>").unwrap();
        let rec_mixed = Record {
            tx_id: 2,
            families: Some(f_a.clone()),
            before: vec![
                Before {
                    target: "gsettings:font-name".into(),
                    group: "gtk".into(),
                    value: Some("Adwaita Sans 11".into()),
                    created: false,
                    written: None,
                    pending_written: None,
                },
                Before {
                    target: FONTCONFIG_REL.into(),
                    group: "fontconfig".into(),
                    value: Some("<fontconfig><!-- custom --></fontconfig>".into()),
                    created: false,
                    written: Some(digest_tag(&fontconfig_body(&f_a))),
                    pending_written: None,
                },
            ],
        };
        gs.0.borrow_mut().insert("font-name".into(), f_a.gtk_ui());
        std::fs::write(&dropin, fontconfig_body(&f_a)).unwrap();
        save_record(&env, &rec_mixed).unwrap();

        admin::apply_for_invoker(&invoker, Some(&cfg_dir), &f_c).unwrap();
        let rec_after = load_with_journal(&env.record).unwrap().unwrap();
        assert_eq!(rec_after.families, Some(f_a.clone()), "GTK recovery families must remain intact");
        assert_eq!(
            rec_after.before.iter().find(|b| b.target == FONTCONFIG_REL).unwrap().written.as_deref(),
            Some(dig_c.as_str())
        );
        restore(&env, &gs).unwrap();
        assert_eq!(gs_value(&gs, "font-name").as_deref(), Some("Adwaita Sans 11"));
        assert_eq!(std::fs::read_to_string(&dropin).unwrap(), "<fontconfig><!-- custom --></fontconfig>");
    }

    #[test]
    fn reconcile_checked_flags_only_host_fontconfig_failures() {
        use std::os::unix::fs::PermissionsExt as _;

        if unsafe { libc::geteuid() } == 0 {
            return;
        }
        let root = tempfile::tempdir().unwrap();
        let env = ApplyEnv::under(root.path());
        let conf_d = env.config.join("fontconfig/conf.d");
        std::fs::create_dir_all(&conf_d).unwrap();
        // Unrecorded Mandara drop-in in unwritable dir; GTK-only sync runs & fails in GTK dir.
        std::fs::write(conf_d.join("50-mandara-fonts.conf"), fontconfig_body(&families())).unwrap();
        std::fs::set_permissions(&conf_d, std::fs::Permissions::from_mode(0o555)).unwrap();

        let gtk3 = env.config.join("gtk-3.0");
        std::fs::create_dir_all(&gtk3).unwrap();
        std::fs::set_permissions(&gtk3, std::fs::Permissions::from_mode(0o555)).unwrap();

        let mut cfg = mandara_config::ShellConfig::default();
        cfg.typography.sync.enabled = true;
        cfg.typography.sync.fontconfig = false;
        cfg.typography.sync.browsers = false;
        cfg.typography.sync.gtk = true;

        let gtk_err = reconcile_checked(&cfg, &env, &FakeGs::default()).unwrap_err();
        assert!(!gtk_err.host_fontconfig_failed, "GTK-only failure must not trigger fontconfig hint: {gtk_err}");

        // Now enable fontconfig with a different family so host fontconfig actually needs writing.
        cfg.typography.sync.fontconfig = true;
        cfg.typography.ui_font = "Cairo".into();
        let fc_err = reconcile_checked(&cfg, &env, &FakeGs::default()).unwrap_err();
        assert!(fc_err.host_fontconfig_failed, "host fontconfig write failure must set host_fontconfig_failed: {fc_err}");

        std::fs::set_permissions(&conf_d, std::fs::Permissions::from_mode(0o755)).unwrap();
        std::fs::set_permissions(&gtk3, std::fs::Permissions::from_mode(0o755)).unwrap();

        // Restore failure on GTK only vs recorded host fontconfig.
        let mut fc_rec_env = ApplyEnv::under(&root.path().join("restore-host-fc"));
        fc_rec_env.flatpak_apps = None;
        let mut fc_only_cfg = mandara_config::ShellConfig::default();
        fc_only_cfg.typography.sync.enabled = true;
        fc_only_cfg.typography.sync.fontconfig = true;
        reconcile_checked(&fc_only_cfg, &fc_rec_env, &FakeGs::default()).unwrap();
        let fc_rec_conf_d = fc_rec_env.config.join("fontconfig/conf.d");
        std::fs::set_permissions(&fc_rec_conf_d, std::fs::Permissions::from_mode(0o555)).unwrap();
        fc_only_cfg.typography.sync.enabled = false;
        let restore_fc_err = reconcile_checked(&fc_only_cfg, &fc_rec_env, &FakeGs::default()).unwrap_err();
        assert!(restore_fc_err.host_fontconfig_failed, "host fontconfig restore failure must set host_fontconfig_failed: {restore_fc_err}");
        std::fs::set_permissions(&fc_rec_conf_d, std::fs::Permissions::from_mode(0o755)).unwrap();

        // Final checkpoint failure after host Fontconfig write failure must preserve
        // accumulated errors AND `host_fontconfig_failed = true`.
        let err = finalize_apply(
            Report::default(),
            vec!["host fontconfig permission denied".into()],
            true,
            Err("record checkpoint failed".into()),
        )
        .unwrap_err();
        assert!(err.host_fontconfig_failed);
        assert!(err.message.contains("host fontconfig permission denied"));
        assert!(err.message.contains("record checkpoint failed"));
    }

    #[test]
    fn family_whitespace_normalization_matches_across_config_cli_and_admin() {
        use std::os::unix::fs::PermissionsExt as _;

        let mut cfg = mandara_config::ShellConfig::default();
        cfg.typography.ui_font = " Inter ".into();
        cfg.typography.display_font = " Alexandria ".into();
        cfg.typography.arabic_font = "   ".into();
        cfg.typography.mono_font = " JetBrains Mono ".into();
        cfg.typography.sync.enabled = true;
        cfg.typography.sync.fontconfig = true;

        let derived = Families::from_typography(&cfg.typography);
        assert_eq!(derived.ui, "Inter");
        assert_eq!(derived.display, "Alexandria");
        assert_eq!(derived.arabic, "");
        assert_eq!(derived.mono, "JetBrains Mono");

        let parsed = admin::Action::parse(&[
            "apply".into(),
            "--ui".into(),
            cfg.typography.ui_font.clone(),
            "--display".into(),
            cfg.typography.display_font.clone(),
            "--arabic".into(),
            cfg.typography.arabic_font.clone(),
            "--mono".into(),
            cfg.typography.mono_font.clone(),
        ])
        .unwrap();
        let admin::Action::Apply { families: admin_families, .. } = parsed else { unreachable!() };
        assert_eq!(admin_families, derived);

        let untrimmed = Families {
            ui: cfg.typography.ui_font.clone(),
            display: cfg.typography.display_font.clone(),
            arabic: cfg.typography.arabic_font.clone(),
            mono: cfg.typography.mono_font.clone(),
            fallback: cfg.typography.fallback_fonts.clone(),
        };
        assert_eq!(fontconfig_body(&untrimmed), fontconfig_body(&derived));
        assert_eq!(fontconfig_body(&admin_families), fontconfig_body(&derived));

        // Elevated apply followed by unprivileged diagnosis matches cleanly when Arabic is empty and UI had whitespace.
        let root = tempfile::tempdir().unwrap();
        let home = root.path().join("home-trim");
        std::fs::create_dir_all(&home).unwrap();
        let cfg_dir = home.join(".config");
        let env = ApplyEnv { config: cfg_dir.clone(), record: cfg_dir.join("mandara/generated").join(RECORD_FILE), flatpak_apps: None };
        let invoker = admin::Invoker { uid: unsafe { libc::geteuid() }, gid: unsafe { libc::getegid() }, home };
        admin::apply_for_invoker(&invoker, Some(&cfg_dir), &admin_families).unwrap();
        if unsafe { libc::geteuid() } != 0 {
            let conf_d = cfg_dir.join("fontconfig/conf.d");
            std::fs::set_permissions(&conf_d, std::fs::Permissions::from_mode(0o555)).unwrap();
            assert_eq!(fontconfig_action_needed(&cfg, &env), None);
            std::fs::set_permissions(&conf_d, std::fs::Permissions::from_mode(0o755)).unwrap();
        }
    }

    #[test]
    fn fontconfig_includes_user_fallback_fonts_for_sans_only() {
        let f = Families {
            ui: "Geist".into(),
            display: "Alexandria".into(),
            arabic: "Noto Sans Arabic".into(),
            mono: "GeistMono Nerd Font Mono".into(),
            fallback: vec![
                "  IBM Plex Sans JP ".into(),
                "".into(),
                "Pretendard".into(),
                "pretendard".into(),
                "Geist".into(),
            ],
        };
        let xml = fontconfig_body(&f);
        assert!(
            xml.contains("<family>sans-serif</family>\n    <prefer><family>Geist</family><family>Noto Sans Arabic</family><family>IBM Plex Sans JP</family><family>Pretendard</family></prefer>"),
            "{xml}"
        );
        assert!(
            xml.contains("<family>system-ui</family>\n    <prefer><family>Geist</family><family>Noto Sans Arabic</family><family>IBM Plex Sans JP</family><family>Pretendard</family></prefer>"),
            "{xml}"
        );
        assert!(
            xml.contains("<family>monospace</family>\n    <prefer><family>GeistMono Nerd Font Mono</family><family>Noto Sans Arabic</family></prefer>"),
            "monospace should not include proportional sans fallbacks:\n{xml}"
        );
        assert!(
            xml.contains("<test name=\"family\" qual=\"all\" compare=\"not_eq\"><string>serif</string></test>\n    <test name=\"family\" qual=\"all\" compare=\"not_eq\"><string>monospace</string></test>\n    <test name=\"family\" qual=\"all\" compare=\"not_eq\"><string>GeistMono Nerd Font Mono</string></test>\n    <test name=\"family\" compare=\"eq\"><string>Geist</string></test>\n    <edit name=\"family\" mode=\"append\" binding=\"strong\"><string>Noto Sans Arabic</string><string>IBM Plex Sans JP</string><string>Pretendard</string></edit>"),
            "{xml}"
        );
        assert_eq!(
            xml.matches("<test name=\"family\" compare=\"eq\"><string>Geist</string></test>").count(),
            1,
            "UI family should have a single combined match block:\n{xml}"
        );

        // Empty arabic still emits user fallback match for UI, and ui == arabic avoids duplicating arabic
        // while keeping user fallbacks off serif/monospace queries.
        let no_arabic = Families { arabic: String::new(), ..f.clone() };
        let no_arabic_xml = fontconfig_body(&no_arabic);
        assert!(
            no_arabic_xml.contains("<test name=\"family\" qual=\"all\" compare=\"not_eq\"><string>serif</string></test>\n    <test name=\"family\" qual=\"all\" compare=\"not_eq\"><string>monospace</string></test>\n    <test name=\"family\" qual=\"all\" compare=\"not_eq\"><string>GeistMono Nerd Font Mono</string></test>\n    <test name=\"family\" compare=\"eq\"><string>Geist</string></test>\n    <edit name=\"family\" mode=\"append\" binding=\"strong\"><string>IBM Plex Sans JP</string><string>Pretendard</string></edit>"),
            "{no_arabic_xml}"
        );
        let same_ui_ar = Families { ui: "Alexandria".into(), arabic: "Alexandria".into(), fallback: vec!["Pretendard".into()], ..f.clone() };
        let same_xml = fontconfig_body(&same_ui_ar);
        assert!(
            same_xml.contains("<test name=\"family\" qual=\"all\" compare=\"not_eq\"><string>serif</string></test>\n    <test name=\"family\" qual=\"all\" compare=\"not_eq\"><string>monospace</string></test>\n    <test name=\"family\" qual=\"all\" compare=\"not_eq\"><string>GeistMono Nerd Font Mono</string></test>\n    <test name=\"family\" compare=\"eq\"><string>Alexandria</string></test>\n    <edit name=\"family\" mode=\"append\" binding=\"strong\"><string>Pretendard</string></edit>"),
            "{same_xml}"
        );
        assert_eq!(
            same_xml.matches("<test name=\"family\" compare=\"eq\"><string>Alexandria</string></test>").count(),
            1,
            "{same_xml}"
        );

        // Runtime Fontconfig check when `ui == arabic`: sans-serif and UI queries
        // resolve Hangul via the user fallback, while monospace stays untouched.
        if let Ok(fc) = std::process::Command::new("fc-match").arg("--version").output()
            && fc.status.success()
        {
            let root = tempfile::tempdir().unwrap();
            let fonts_dir = root.path().join("fonts");
            let cache_dir = root.path().join("cache");
            let home_dir = root.path().join("home");
            std::fs::create_dir_all(&fonts_dir).unwrap();
            std::fs::create_dir_all(&cache_dir).unwrap();
            std::fs::create_dir_all(&home_dir).unwrap();

            std::fs::write(fonts_dir.join("TestShared.ttf"), build_minimal_ttf("TestShared", &[(0x0020, 0x007E), (0x0600, 0x06FF)], false)).unwrap();
            std::fs::write(fonts_dir.join("TestMono.ttf"), build_minimal_ttf("TestMono", &[(0x0020, 0x007E)], true)).unwrap();
            std::fs::write(fonts_dir.join("TestFallback.ttf"), build_minimal_ttf("TestFallback", &[(0xAC00, 0xAC10)], false)).unwrap();
            std::fs::write(fonts_dir.join("TestOtherCJK.ttf"), build_minimal_ttf("TestOtherCJK", &[(0xAC00, 0xAC10)], false)).unwrap();

            let shared = Families {
                ui: "TestShared".into(),
                display: "TestShared".into(),
                arabic: "TestShared".into(),
                mono: "TestMono".into(),
                fallback: vec!["TestFallback".into()],
            };
            let rules_path = root.path().join("mandara.conf");
            std::fs::write(&rules_path, fontconfig_body(&shared)).unwrap();
            let fc_conf = root.path().join("fonts.conf");
            std::fs::write(
                &fc_conf,
                format!(
                    "<?xml version=\"1.0\"?>\n\
                     <!DOCTYPE fontconfig SYSTEM \"urn:fontconfig:fonts.dtd\">\n\
                     <fontconfig>\n\
                       <dir>{}</dir>\n\
                       <cachedir>{}</cachedir>\n\
                       <include>{}</include>\n\
                       <alias><family>monospace</family><prefer><family>TestOtherCJK</family></prefer></alias>\n\
                     </fontconfig>\n",
                    fonts_dir.display(),
                    cache_dir.display(),
                    rules_path.display(),
                ),
            )
            .unwrap();
            let fc_match = |pat: &str| -> String {
                let out = std::process::Command::new("fc-match")
                    .env("FONTCONFIG_FILE", &fc_conf)
                    .env("HOME", &home_dir)
                    .args(["-f", "%{family}", pat])
                    .output()
                    .expect("fc-match runs");
                assert!(out.status.success(), "fc-match failed for {pat}: {}", String::from_utf8_lossy(&out.stderr));
                String::from_utf8_lossy(&out.stdout).trim().to_string()
            };
            assert_eq!(fc_match("sans-serif:charset=ac00"), "TestFallback");
            assert_eq!(fc_match("TestShared:charset=ac00"), "TestFallback");
            assert_eq!(fc_match("monospace:charset=ac00"), "TestOtherCJK");
        }

        // First automatic write stages `pending_written` digest before touching disk
        // so even a downgrade/older release that ignores `fallback` can still restore.
        {
            let root = tempfile::tempdir().unwrap();
            let env = ApplyEnv::under(root.path());
            let mut rec = Record::default();
            let mut report = Report::default();
            let body = fontconfig_body(&f);
            let digest = digest_tag(&body);
            // Simulate a Flatpak journal remember written right before `write` lands.
            let mut journal = RecordJournal::open(&env.record, 1, &rec).unwrap();
            let fp_path = root.path().join("fp.conf");
            apply_fontconfig_at(&env, &mut rec, &mut report, Some(&mut journal), "flatpak:org.test.Stage", &fp_path, &body, &digest).unwrap();
            drop(journal);
            let journal_text = std::fs::read_to_string(RecordJournal::path_for(&env.record)).unwrap();
            let first_line = journal_text.lines().next().expect("remember journal line");
            let first_entry: JournalLine = serde_json::from_str(first_line).unwrap();
            match first_entry.op {
                JournalOp::Remember { before } => {
                    assert_eq!(before.pending_written.as_deref(), Some(digest.as_str()));
                }
                _ => panic!("expected Remember as first journal op: {first_line}"),
            }

            // Simulate an interrupted first host write where the drop-in landed with
            // custom fallbacks while `written` stayed `None` and an older release
            // dropped `fallback` from `record.families`.
            let interrupted_env = ApplyEnv::under(&root.path().join("interrupted"));
            let dropin = interrupted_env.config.join(FONTCONFIG_REL);
            std::fs::create_dir_all(dropin.parent().unwrap()).unwrap();
            std::fs::write(&dropin, &body).unwrap();
            let mut legacy_families = f.clone();
            legacy_families.fallback.clear();
            save_record(
                &interrupted_env,
                &Record {
                    tx_id: 1,
                    families: Some(legacy_families),
                    before: vec![Before {
                        target: FONTCONFIG_REL.into(),
                        group: "fontconfig".into(),
                        value: None,
                        created: true,
                        written: None,
                        pending_written: Some(digest),
                    }],
                },
            )
            .unwrap();
            let gs = FakeGs::default();
            let res = restore(&interrupted_env, &gs).unwrap();
            assert!(res.kept.is_empty(), "interrupted first write must restore cleanly: {res:?}");
            assert!(!dropin.exists());
        }

        let parsed = admin::Action::parse(&[
            "apply".into(),
            "--ui".into(),
            "Geist".into(),
            "--display".into(),
            "Alexandria".into(),
            "--arabic".into(),
            "Noto Sans Arabic".into(),
            "--mono".into(),
            "GeistMono Nerd Font Mono".into(),
            "--fallback".into(),
            "IBM Plex Sans JP".into(),
            "--fallback".into(),
            "Pretendard".into(),
        ])
        .unwrap();
        let admin::Action::Apply { families: parsed_f, .. } = parsed else { unreachable!() };
        assert_eq!(parsed_f.fallback, vec!["IBM Plex Sans JP", "Pretendard"]);

        // Existing font-sync.json records without a `fallback` key still deserialize.
        let legacy: Families = serde_json::from_str(
            r#"{"ui":"Inter","display":"Alexandria","arabic":"Alexandria","mono":"JetBrains Mono"}"#,
        )
        .unwrap();
        assert!(legacy.fallback.is_empty());
    }
}
