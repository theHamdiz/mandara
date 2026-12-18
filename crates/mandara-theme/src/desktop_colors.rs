//! `$XDG_RUNTIME_DIR/desktop-colors.toml`: the palette for apps that draw
//! their own controls (#397).
//!
//! The format is the desktop-neutral `desktop-colors` draft, version 1
//! (<https://github.com/skwir-org/skwir/blob/main/docs/desktop-colors.md>):
//! `version`, `name` and one table for the look in use, each colour an
//! opaque `#rrggbb`. [`render`] is a pure function of the palette;
//! [`Publisher`] writes it whole (a temporary file in the same folder,
//! synced, then renamed over the old one) and only when its bytes change.
//!
//! The written file meets the draft's contrast targets even when a palette
//! (a user theme, a wallpaper or the tuning sliders) does not: `text` and
//! `accent_text` move in lightness as little as needed, and the palette
//! itself is never changed. Every built-in theme already meets them in both
//! looks, so for those the file is the palette, key for key.

use std::fmt::Write as _;
use std::io::{Read as _, Write as _};
use std::path::{Path, PathBuf};

use crate::color::Color;
use crate::palette::MandaraPalette;
use crate::templates::ansi;

/// The file's name inside `$XDG_RUNTIME_DIR`.
pub const FILE_NAME: &str = "desktop-colors.toml";
/// The format's version written in the file.
pub const VERSION: u32 = 1;
/// The desktop's name, as readers show it ("Automatic (Mandara)").
pub const NAME: &str = "Mandara";
/// The first lines of every file Mandara writes ([`VERSION`] and [`NAME`]):
/// how a file is told to still be Mandara's own before it is removed.
const HEADER: &str = "version = 1\nname = \"Mandara\"\n";
/// The format's size limit; a rendered palette stays far below it.
pub const MAX_BYTES: usize = 64 * 1024;
/// WCAG contrast the draft asks of text on its ground (`text` on
/// `background`, `accent_text` on `accent`).
pub const TEXT_CONTRAST: f32 = 4.5;
/// Halvings of the lightness interval searched for readable text: steps
/// of 1/4096, finer than 8-bit colour.
const CONTRAST_SEARCH_STEPS: u32 = 12;
/// Every rendered file is under 500 bytes (fixed keys and colour widths):
/// one allocation holds it.
const RENDER_CAPACITY: usize = 512;
/// Prefix of the temporary file renamed over [`FILE_NAME`].
const TEMP_PREFIX: &str = ".desktop-colors-";

/// The colours written, in the file's order, after the contrast guard.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Roles {
    pub background: Color,
    pub chrome: Color,
    pub sidebar: Color,
    pub text: Color,
    pub text_muted: Color,
    pub border: Color,
    pub accent: Color,
    pub accent_text: Color,
    pub error: Color,
    pub warning: Color,
    pub success: Color,
    pub terminal: [Color; 16],
}

impl Roles {
    /// The palette's colours under the format's role names. Only `text`
    /// and `accent_text` may differ from the palette, and only as far as
    /// [`TEXT_CONTRAST`] needs.
    pub fn of(p: &MandaraPalette) -> Self {
        Self {
            background: p.surface_base,
            chrome: p.surface_container,
            sidebar: p.surface_container_low,
            text: readable(p.on_surface, p.surface_base),
            text_muted: p.on_surface_variant,
            border: p.outline,
            accent: p.primary,
            accent_text: readable(p.on_primary, p.primary),
            error: p.urgent_coral,
            warning: p.warning_amber,
            success: p.success_emerald,
            terminal: ansi(p),
        }
    }

    /// `(key, colour)` in the file's order, without the terminal.
    fn named(&self) -> [(&'static str, Color); 11] {
        [
            ("background", self.background),
            ("chrome", self.chrome),
            ("sidebar", self.sidebar),
            ("text", self.text),
            ("text_muted", self.text_muted),
            ("border", self.border),
            ("accent", self.accent),
            ("accent_text", self.accent_text),
            ("error", self.error),
            ("warning", self.warning),
            ("success", self.success),
        ]
    }
}

/// `c` as the opaque 8-bit colour the file holds.
fn written(c: Color) -> Color {
    let [r, g, b, _] = c.to_rgba8();
    Color::from_rgba8(r, g, b, u8::MAX)
}

/// Whether `fg` on `bg`, both as written, reaches [`TEXT_CONTRAST`].
fn reads(fg: Color, bg: Color) -> bool {
    written(fg).contrast_ratio(written(bg)) >= TEXT_CONTRAST
}

/// `text` moved in lightness, as little as needed, until it reads on
/// `ground`; unchanged when it already does. Its hue and chroma stay (as far
/// as the gamut allows). Black or white reads on any opaque ground, so a
/// result always exists.
fn readable(text: Color, ground: Color) -> Color {
    if reads(text, ground) {
        return text;
    }
    let at = |lightness: f32| text.with_lightness(lightness).gamut_mapped();
    // Toward white, then toward black: where the far end reads, a binary
    // search finds the nearest lightness that does (contrast only falls and
    // then rises along the way, so "reads" flips once).
    let nearest = |end: f32| {
        if !reads(at(end), ground) {
            return None;
        }
        let (mut near, mut far) = (text.lightness(), end);
        for _ in 0..CONTRAST_SEARCH_STEPS {
            let mid = (near + far) / 2.0;
            if reads(at(mid), ground) { far = mid } else { near = mid }
        }
        Some((far, at(far)))
    };
    match (nearest(1.0), nearest(0.0)) {
        (Some((up, lighter)), Some((down, darker))) => {
            if (up - text.lightness()).abs() <= (text.lightness() - down).abs() { lighter } else { darker }
        }
        (Some((_, c)), None) | (None, Some((_, c))) => c,
        (None, None) => ground.best_on(Color::hex("#ffffff"), Color::hex("#000000")),
    }
}

/// Appends `"#rrggbb"`, quoted.
fn push_hex(out: &mut String, c: Color) {
    let [r, g, b, _] = c.to_rgba8();
    let _ = write!(out, "\"#{r:02x}{g:02x}{b:02x}\"");
}

/// The file for `p`: its look's table only (`[dark]` or `[light]`).
pub fn render(p: &MandaraPalette) -> String {
    let mut out = String::new();
    render_into(p, &mut out);
    out
}

/// [`render`] into a reused buffer (cleared first).
pub fn render_into(p: &MandaraPalette, out: &mut String) {
    out.clear();
    out.reserve(RENDER_CAPACITY);
    let roles = Roles::of(p);
    out.push_str(HEADER);
    let _ = write!(out, "\n[{}]\n", if p.is_dark { "dark" } else { "light" });
    for (key, color) in roles.named() {
        out.push_str(key);
        out.push_str(" = ");
        push_hex(out, color);
        out.push('\n');
    }
    // Black … white, then their bright forms: one line each.
    out.push_str("terminal = [\n");
    for row in roles.terminal.chunks(8) {
        out.push_str("    ");
        for (i, color) in row.iter().enumerate() {
            if i > 0 {
                out.push_str(", ");
            }
            push_hex(out, *color);
        }
        out.push_str(",\n");
    }
    out.push_str("]\n");
}

/// The folder the file goes in: `XDG_RUNTIME_DIR` when it is set to an
/// absolute path, else `None` (the draft: write nothing). Whether it is a
/// directory is checked when writing, off the UI thread.
pub fn runtime_dir_from(value: Option<std::ffi::OsString>) -> Option<PathBuf> {
    let path = PathBuf::from(value?);
    path.is_absolute().then_some(path)
}

/// [`runtime_dir_from`] the environment.
pub fn runtime_dir() -> Option<PathBuf> {
    runtime_dir_from(std::env::var_os("XDG_RUNTIME_DIR"))
}

/// What a [`Publisher`] call did.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Outcome {
    /// The file was written.
    Written,
    /// The file already held these bytes; nothing was written.
    Unchanged,
    /// The file was removed.
    Removed,
    /// There was no file to remove.
    Absent,
    /// The file was left: it was written again since it was stamped (see
    /// [`remove_if_unchanged`]).
    Kept,
    /// `XDG_RUNTIME_DIR` is unset or not a directory: nothing was written.
    NoRuntimeDir,
}

/// Mandara's own refusal to touch the path (a link, not a plain file,
/// another desktop's file, too large): deliberate and lasting, unlike an
/// I/O failure. Carried inside the [`std::io::Error`]; see [`is_refusal`].
#[derive(Debug)]
struct Refusal(String);

impl std::fmt::Display for Refusal {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(&self.0)
    }
}

impl std::error::Error for Refusal {}

fn refused(what: &str) -> std::io::Error {
    std::io::Error::new(std::io::ErrorKind::InvalidInput, Refusal(format!("{FILE_NAME} {what}")))
}

/// Whether `error` is Mandara refusing to touch the path, which trying
/// again will not change, rather than a failure of the filesystem (an
/// `InvalidInput` from the system is not one).
pub fn is_refusal(error: &std::io::Error) -> bool {
    error.get_ref().is_some_and(|inner| inner.is::<Refusal>())
}

/// Refuses a symbolic link or anything but a regular file at `target`,
/// without following it. `Ok(false)`: nothing there.
fn regular_file_at(target: &Path) -> std::io::Result<bool> {
    match std::fs::symlink_metadata(target) {
        Ok(meta) if meta.file_type().is_symlink() => Err(refused("is a symbolic link; it is left alone")),
        Ok(meta) if !meta.is_file() => Err(refused("is not a regular file; it is left alone")),
        Ok(_) => Ok(true),
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => Ok(false),
        Err(error) => Err(error),
    }
}

/// Up to `limit` bytes from the start of the regular file at `target`;
/// `None` when nothing is there.
fn read_head(target: &Path, limit: usize) -> std::io::Result<Option<Vec<u8>>> {
    if !regular_file_at(target)? {
        return Ok(None);
    }
    use std::os::unix::fs::OpenOptionsExt as _;
    // O_NOFOLLOW: a link swapped in after the check is not read through.
    let file = std::fs::OpenOptions::new().read(true).custom_flags(libc::O_NOFOLLOW).open(target)?;
    let mut found = Vec::with_capacity(limit);
    file.take(limit as u64).read_to_end(&mut found)?;
    Ok(Some(found))
}

/// Whether the regular file at `target` holds exactly `body`.
fn holds(target: &Path, body: &str) -> std::io::Result<bool> {
    Ok(read_head(target, body.len() + 1)?.is_some_and(|found| found == body.as_bytes()))
}

/// Writes `body` to `dir/`[`FILE_NAME`] whole: a temporary file in `dir`
/// (mode 0600), synced, renamed over the target, then the folder synced. A
/// reader sees the old file or the new one, never part of one. A symbolic
/// link or anything but a regular file at the target is refused and left
/// as it is. `body` is never more than [`MAX_BYTES`].
pub fn write_atomic(dir: &Path, body: &str) -> std::io::Result<()> {
    if body.len() > MAX_BYTES {
        return Err(refused("would be larger than 64 KiB"));
    }
    let target = dir.join(FILE_NAME);
    regular_file_at(&target)?;
    let mut temporary = tempfile::Builder::new().prefix(TEMP_PREFIX).tempfile_in(dir)?;
    temporary.write_all(body.as_bytes())?;
    temporary.as_file().sync_all()?;
    // rename(2) replaces the directory entry: it never writes through a
    // link that appeared after the check above.
    temporary.persist(&target).map_err(|error| error.error)?;
    sync_folder(dir)
}

#[cfg(test)]
thread_local! {
    /// Test seam: the next folder sync on this thread fails (after the rename).
    static FAIL_NEXT_FOLDER_SYNC: std::cell::Cell<bool> = const { std::cell::Cell::new(false) };
    /// Test seam: runs between checking the file and unlinking it.
    static BEFORE_UNLINK: std::cell::RefCell<Option<Box<dyn FnOnce(&Path)>>> = const { std::cell::RefCell::new(None) };
}

/// Makes the rename into `dir` durable.
fn sync_folder(dir: &Path) -> std::io::Result<()> {
    #[cfg(test)]
    if FAIL_NEXT_FOLDER_SYNC.with(|fail| fail.replace(false)) {
        return Err(std::io::Error::from_raw_os_error(libc::EIO));
    }
    std::fs::File::open(dir)?.sync_all()
}

/// Whether `dir` is a folder. A path that is missing or not a folder is
/// `Ok(false)` (no runtime folder); one that cannot be looked at (no
/// permission to reach it) is an error, to be tried again.
fn is_folder(dir: &Path) -> std::io::Result<bool> {
    match std::fs::metadata(dir) {
        Ok(meta) => Ok(meta.is_dir()),
        Err(error) if matches!(error.kind(), std::io::ErrorKind::NotFound | std::io::ErrorKind::NotADirectory) => Ok(false),
        Err(error) => Err(error),
    }
}

/// One write of the file: every write is a new file renamed into place, so a
/// later one (Mandara's or another desktop's) has another stamp.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Stamp {
    dev: u64,
    ino: u64,
    modified: (i64, i64),
    len: u64,
}

impl Stamp {
    fn of(meta: &std::fs::Metadata) -> Self {
        use std::os::unix::fs::MetadataExt as _;
        Self { dev: meta.dev(), ino: meta.ino(), modified: (meta.mtime(), meta.mtime_nsec()), len: meta.len() }
    }
}

/// The [`Stamp`] of the regular file at `dir/`[`FILE_NAME`] (never through a
/// link); `None` when there is none.
pub fn stamp(dir: &Path) -> std::io::Result<Option<Stamp>> {
    match std::fs::symlink_metadata(dir.join(FILE_NAME)) {
        Ok(meta) if meta.file_type().is_file() => Ok(Some(Stamp::of(&meta))),
        Ok(_) => Ok(None),
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => Ok(None),
        Err(error) => Err(error),
    }
}

/// Removes `dir/`[`FILE_NAME`] when it is still Mandara's own: a regular
/// file (never a link) that starts with [`HEADER`]. A file another program
/// wrote there since is refused and left as it is.
pub fn remove(dir: &Path) -> std::io::Result<Outcome> {
    remove_where(dir, None)
}

/// [`remove`], only while the file is still the write `left` stamped:
/// written again since (by a newer shell or another desktop), it is
/// [`Outcome::Kept`].
pub fn remove_if_unchanged(dir: &Path, left: Stamp) -> std::io::Result<Outcome> {
    remove_where(dir, Some(left))
}

fn remove_where(dir: &Path, left: Option<Stamp>) -> std::io::Result<Outcome> {
    use std::os::unix::fs::{MetadataExt as _, OpenOptionsExt as _};
    let target = dir.join(FILE_NAME);
    if !regular_file_at(&target)? {
        return Ok(Outcome::Absent);
    }
    // The header is read from the file opened here (never through a link),
    // and the file unlinked only while the path still names that same file:
    // one put in its place meanwhile (another desktop's) is left alone.
    let file = match std::fs::OpenOptions::new().read(true).custom_flags(libc::O_NOFOLLOW).open(&target) {
        Ok(file) => file,
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Ok(Outcome::Absent),
        Err(error) => return Err(error),
    };
    let checked = file.metadata()?;
    if left.is_some_and(|left| left != Stamp::of(&checked)) {
        return Ok(Outcome::Kept);
    }
    let mut head = Vec::with_capacity(HEADER.len());
    (&file).take(HEADER.len() as u64).read_to_end(&mut head)?;
    if head != HEADER.as_bytes() {
        return Err(refused("was not written by Mandara; it is left alone"));
    }
    #[cfg(test)]
    if let Some(hook) = BEFORE_UNLINK.with(|hook| hook.borrow_mut().take()) {
        hook(&target);
    }
    match std::fs::symlink_metadata(&target) {
        Ok(now) if now.dev() == checked.dev() && now.ino() == checked.ino() => {}
        Ok(_) => return Err(refused("was replaced while it was checked; it is left alone")),
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Ok(Outcome::Absent),
        Err(error) => return Err(error),
    }
    match std::fs::remove_file(&target) {
        Ok(()) => Ok(Outcome::Removed),
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => Ok(Outcome::Absent),
        Err(error) => Err(error),
    }
}

/// Keeps the file in step with the palette: renders into a reused buffer
/// and writes only when the bytes differ from the last write (or, on the
/// first call, from the file a previous run of the shell left).
#[derive(Debug, Default)]
pub struct Publisher {
    dir: Option<PathBuf>,
    /// The bytes last written or found in place; empty when none are.
    written: String,
    scratch: String,
    /// A write failed, possibly after its rename: the folder may still
    /// need syncing before bytes found in place count as written.
    unsynced: bool,
}

impl Publisher {
    /// Writes into `dir` (`None`: writes nothing).
    pub fn new(dir: Option<PathBuf>) -> Self {
        Self { dir, written: String::new(), scratch: String::new(), unsynced: false }
    }

    /// Writes into `$XDG_RUNTIME_DIR`.
    pub fn from_env() -> Self {
        Self::new(runtime_dir())
    }

    /// Renders `p` and writes it when its bytes changed. Blocking: call it
    /// off the UI thread.
    pub fn publish(&mut self, p: &MandaraPalette) -> std::io::Result<Outcome> {
        let Self { dir, written, scratch, unsynced } = self;
        let Some(dir) = dir.as_deref() else { return Ok(Outcome::NoRuntimeDir) };
        if !is_folder(dir)? {
            written.clear();
            return Ok(Outcome::NoRuntimeDir);
        }
        render_into(p, scratch);
        if scratch == written {
            return Ok(Outcome::Unchanged);
        }
        if written.is_empty() && holds(&dir.join(FILE_NAME), scratch)? {
            // Bytes a failed write may have renamed into place: finish it.
            if *unsynced {
                sync_folder(dir)?;
                *unsynced = false;
            }
            std::mem::swap(written, scratch);
            return Ok(Outcome::Unchanged);
        }
        if let Err(error) = write_atomic(dir, scratch) {
            // The rename may have happened before the error (a folder that
            // cannot be synced): what is on disk is unknown now, so the next
            // call reads it again instead of trusting the last write.
            written.clear();
            *unsynced = true;
            return Err(error);
        }
        *unsynced = false;
        std::mem::swap(written, scratch);
        Ok(Outcome::Written)
    }

    /// Removes the file (switched off, or the shell quitting) and forgets
    /// what was written, releasing the buffers. Blocking.
    pub fn withdraw(&mut self) -> std::io::Result<Outcome> {
        self.written = String::new();
        self.scratch = String::new();
        self.unsynced = false;
        match self.dir.as_deref() {
            Some(dir) if is_folder(dir)? => remove(dir),
            _ => Ok(Outcome::NoRuntimeDir),
        }
    }
}

#[cfg(test)]
mod tests;
