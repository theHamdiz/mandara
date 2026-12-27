//! Playhead, Mandara's Music app (edinabazi/playhead), on a home-folder
//! install, as agreed with its author in edinabazi/playhead#130:
//!
//! 1. **Release tags only.** The newest published release of [`REPO`]
//!    (never `main`, a draft or a pre-release) that carries this system's
//!    `Playhead-linux-<arch>.tar.gz` and a `SHA256SUMS` listing it. A
//!    release without checksums is passed over.
//! 2. **Its own folder** in Mandara's data folder, made and replaced as the
//!    other apps' ([`super::bundled`]). Your library and settings are
//!    Playhead's own and stay when the copy is updated or removed.
//! 3. **In the app menu** as Playhead writes the entry itself: it writes
//!    its entry again at every launch, so a mark of Mandara's wouldn't
//!    last. The entry is Mandara's copy's while it starts that copy
//!    ([`starts`]).
//!
//! A tarball copy of Playhead never updates itself, so nobody is told
//! twice. Mandara manages Playhead only when `[apps] playhead` is on, on
//! 64-bit glibc Linux, for a Mandara installed in the home folder, and when
//! no other Playhead is installed ([`super::bundled::Blocked`]).

use std::fs;
use std::os::unix::fs::MetadataExt as _;
use std::path::{Path, PathBuf};

use mandara_i18n::{t, tf};

use super::bundled::{App, Limits, PREVIOUS, Release, Status, Update, WorkDir, check_program, download, other_program, seal, secure, swap, sync_dir, sync_filesystem, top_folder, unpack, verify_file, write_file};
use super::{ApplyReport, Method, Progress, fetch};

/// Playhead's GitHub repository.
pub const REPO: &str = "edinabazi/playhead";
pub const NAME: &str = "Playhead";
/// The program, inside its folder.
pub const BINARY: &str = "Playhead";
/// The program's name where a package puts it on PATH (the .deb's).
const PACKAGED_PROGRAM: &str = "playhead";
/// The desktop entry Playhead writes, and its .deb installs.
pub const DESKTOP_ENTRY: &str = "playhead.desktop";
/// The icon, in the tarball and below the data folder.
const TARBALL_ICON: &str = "playhead-icon.png";
const ICON: &str = "icons/hicolor/512x512/apps/playhead.png";
/// How Playhead's releases name this system (`None`: no build for it).
const ARCH: Option<&str> = if cfg!(target_arch = "x86_64") {
    Some("x64")
} else if cfg!(target_arch = "aarch64") {
    Some("arm64")
} else {
    None
};
/// Largest `SHA256SUMS` read.
const MAX_SUMS_BYTES: u64 = 1 << 20;
/// Largest tarball downloaded (1.0.6's is 26 MB).
const MAX_ARCHIVE_BYTES: u64 = 256 << 20;
/// What extraction accepts, far above a release's (3 files, 66 MB in 1.0.6).
const LIMITS: Limits = Limits { entries: 10_000, bytes: 1 << 30 };

/// Playhead, for the code it shares with the other apps.
pub const APP: App = App {
    name: NAME,
    repo: REPO,
    binary: BINARY,
    source_file: mandara_install::files::PLAYHEAD_SOURCE_FILE,
    lock_file: ".playhead.lock",
    work_prefixes: [".playhead-download-", ".playhead-staging-", ".playhead-removed-"],
    cache_file: "playhead-update.json",
    unsupported: mandara_i18n::tk("{app} publishes its Linux build for 64-bit Intel, AMD and Arm systems with glibc only"),
    pick: pick_release,
    cache_holds: |_| true,
};

/// `Playhead-linux-x64.tar.gz`: the same name in every release.
pub fn archive_name(_version: &str) -> String {
    format!("Playhead-linux-{}.tar.gz", ARCH.unwrap_or("none"))
}

/// Playhead's newest usable release in a `releases` list.
pub fn pick_release(body: &[u8]) -> Result<Option<Release>, String> {
    super::bundled::pick_release(body, archive_name, |_| false)
}

/// Playhead publishes builds for x86-64 and 64-bit Arm, linked against
/// glibc.
pub fn supported() -> bool {
    cfg!(all(target_os = "linux", target_env = "gnu")) && ARCH.is_some()
}

/// Where Mandara keeps its copy, and where its desktop entry goes.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Layout {
    /// `~/.local/share/mandara/apps/playhead`.
    pub dir: PathBuf,
    /// `~/.local/share` (`$XDG_DATA_HOME`).
    pub data_home: PathBuf,
}

impl Layout {
    /// The user's.
    pub fn current() -> Layout {
        Layout::under(&mandara_config::paths::data_home())
    }

    /// Below the data folder `data_home`.
    pub fn under(data_home: &Path) -> Layout {
        Layout { dir: data_home.join(mandara_install::files::PLAYHEAD_DIR), data_home: data_home.to_path_buf() }
    }

    /// The folder holding [`Layout::dir`] (staging, the swap and the lock
    /// happen there, on the same filesystem).
    fn parent(&self) -> PathBuf {
        self.dir.parent().map(Path::to_path_buf).unwrap_or_else(|| self.data_home.clone())
    }

    /// The installed program.
    pub fn binary(&self) -> PathBuf {
        self.dir.join(BINARY)
    }

    fn entry(&self) -> PathBuf {
        self.data_home.join("applications").join(DESKTOP_ENTRY)
    }

    fn icon(&self) -> PathBuf {
        self.data_home.join(ICON)
    }

    /// The installed release's version, when Mandara installed it.
    pub fn installed(&self) -> Option<String> {
        APP.installed(&self.dir)
    }
}

/// The status for `[apps] playhead = enabled` (reads the disk and may ask
/// the package manager who owns Mandara: call it off the UI thread).
pub fn status(enabled: bool) -> Status {
    let layout = Layout::current();
    APP.status(&layout.dir, enabled, supported(), |data_dirs| other_copy(&layout, std::env::var_os("PATH").as_deref(), data_dirs))
}

/// A Playhead Mandara didn't install: `playhead` on `path_var` (or in a
/// system bin folder), a system desktop entry in `data_dirs`, or your own
/// entry when it starts another copy (an AppImage or a tarball of yours
/// writes it at every launch; one left by a copy since deleted counts for
/// nothing).
pub fn other_copy(layout: &Layout, path_var: Option<&std::ffi::OsStr>, data_dirs: &[PathBuf]) -> Option<PathBuf> {
    other_program(PACKAGED_PROGRAM, &layout.dir, path_var).or_else(|| data_dirs.iter().map(|d| d.join("applications").join(DESKTOP_ENTRY)).find(|p| p.is_file())).or_else(|| {
        let own = layout.entry();
        (starts(&own, &layout.binary()).unwrap_or(Starts::Another) == Starts::Another).then_some(own)
    })
}

/// Whose program a desktop entry starts.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Starts {
    /// There is no entry.
    Nothing,
    /// Mandara's copy.
    Ours,
    /// Another copy, or something that can't be told.
    Another,
    /// A copy that was deleted since.
    Gone,
}

/// What the desktop entry at `path` starts, `program` being Mandara's copy.
/// The same file under another path is still that copy (`/home` leads to
/// `/var/home` on some systems). An `Exec` that names no absolute path is
/// taken at its word. `Err`: the entry can't be read.
fn starts(path: &Path, program: &Path) -> std::io::Result<Starts> {
    let text = match fs::read_to_string(path) {
        Ok(text) => text,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(Starts::Nothing),
        Err(e) => return Err(e),
    };
    let exec = text.lines().find_map(|l| l.strip_prefix("Exec=")).unwrap_or_default().trim();
    if quoted(program).is_some_and(|ours| exec.strip_prefix(&ours).is_some_and(|rest| rest.is_empty() || rest.starts_with(' '))) {
        return Ok(Starts::Ours);
    }
    let Some(word) = first_word(exec).filter(|word| word.starts_with('/')) else { return Ok(Starts::Another) };
    Ok(match (fs::metadata(word), fs::metadata(program)) {
        (Ok(theirs), Ok(ours)) if (theirs.dev(), theirs.ino()) == (ours.dev(), ours.ino()) => Starts::Ours,
        (Err(e), _) if e.kind() == std::io::ErrorKind::NotFound => Starts::Gone,
        _ => Starts::Another,
    })
}

/// The program of an `Exec` line: its first argument, with the file's
/// string escapes, the quoting and `%%` undone (what [`quoted`] writes).
/// `None` when it can't be told (an open quote, a field code).
fn first_word(exec: &str) -> Option<String> {
    // The file's own string escapes come off first.
    let mut line = String::new();
    let mut chars = exec.chars();
    while let Some(c) = chars.next() {
        match c {
            '\\' => match chars.next()? {
                's' => line.push(' '),
                '\\' => line.push('\\'),
                other => line.extend(['\\', other]),
            },
            c => line.push(c),
        }
    }
    let mut chars = line.chars().peekable();
    let open = chars.next_if_eq(&'"').is_some();
    let mut word = String::new();
    loop {
        match chars.next() {
            None if open => return None,
            None => return Some(word),
            Some('"') if open => return Some(word),
            Some(' ') if !open => return Some(word),
            Some('\\') if open => word.push(chars.next()?),
            Some('"' | '\\') => return None,
            Some('%') => word.push(chars.next_if_eq(&'%')?),
            Some(c) => word.push(c),
        }
    }
}

/// `path` as Playhead writes it in `Exec`: always in quotes, escaped by the
/// Desktop Entry spec's rules. `None` for a path no entry can hold.
fn quoted(path: &Path) -> Option<String> {
    let text = path.to_str().filter(|text| !text.chars().any(char::is_control))?;
    let mut out = String::from("\"");
    for c in text.chars() {
        match c {
            '"' | '`' | '$' => {
                out.push_str("\\\\");
                out.push(c);
            }
            '\\' => out.push_str("\\\\\\\\"),
            '%' => out.push_str("%%"),
            c => out.push(c),
        }
    }
    out.push('"');
    Some(out)
}

/// The desktop entry for `program`, as Playhead 1.0.6 writes it at launch.
fn entry(program: &str) -> String {
    format!(
        "[Desktop Entry]\nName=Playhead\nComment=Local-first desktop music player\nExec={program} %U\nIcon=playhead\nType=Application\nCategories=AudioVideo;Audio;Player;\n\
         MimeType=x-scheme-handler/playhead;audio/mpeg;audio/flac;audio/x-flac;audio/wav;audio/x-wav;audio/mp4;audio/x-m4a;audio/aac;audio/ogg;audio/opus;audio/x-opus+ogg;audio/aiff;audio/x-aiff;audio/x-dsf;audio/x-dff;\n\
         StartupWMClass=playhead\n"
    )
}

/// Installs or updates Playhead to `u`'s release: its `SHA256SUMS`, then
/// the tarball against it. Any failure keeps the installed copy. Refused
/// when the copy isn't the one the check saw any more (removed or updated
/// elsewhere since), and when the folder isn't Mandara's to replace.
pub fn apply(u: &Update, layout: &Layout, progress: &dyn Fn(Progress)) -> Result<ApplyReport, String> {
    let release = &u.release;
    if !u.available {
        return Err(tf("{app} {version} is already installed", &[("app", &NAME), ("version", &release.version)]));
    }
    // Held from the download to the swap: one install at a time.
    let parent = layout.parent();
    let _lock = APP.lock(&parent, &layout.dir)?;
    if fs::symlink_metadata(&layout.dir).is_ok() && !APP.owns(&layout.dir) {
        return Err(tf("{path} holds files Mandara didn't put there, so {app} wasn't installed", &[("app", &NAME), ("path", &layout.dir.display())]));
    }
    if layout.installed() != u.installed {
        return Err(tf("{app} changed since the last check. Check for updates again.", &[("app", &NAME)]));
    }
    // Its checksums aren't signed: they and the tarball come over https.
    secure(&release.sums_url)?;
    secure(&release.archive.url)?;
    let work = WorkDir::new(&parent, APP.work_prefixes[0])?;
    progress(Progress::Step(t("Checking the download…").to_string()));
    let sums = String::from_utf8_lossy(&fetch::get(&release.sums_url, MAX_SUMS_BYTES, &|_| {}).map_err(String::from)?).into_owned();
    let asset = &release.archive;
    progress(Progress::Step(tf("Downloading {app} {version} ({size})…", &[("app", &NAME), ("version", &release.version), ("size", &super::human_size(asset.size))])));
    let path = work.path().join(&asset.file);
    let downloaded = download(&APP, asset, &path, MAX_ARCHIVE_BYTES, progress).map_err(|(e, _)| e)?;
    verify_file(&APP, &path, &sums, &asset.file)?;
    progress(Progress::Step(tf("Installing {app}…", &[("app", &NAME)])));
    let tree = work.path().join("tree");
    unpack(&APP, &path, &tree, &LIMITS)?;
    let root = top_folder(&tree)?;
    check_program(&APP, &root)?;
    seal(&APP, &root, &release.tag, &sync_filesystem)?;
    swap(&root, &layout.dir, work.path())?;
    sync_dir(&parent);
    APP.forget_check();
    Ok(ApplyReport { method: Method::Full, version: release.version.clone(), downloaded, full_size: asset.size, fallback: None, dry_run: false, companions: Vec::new(), incomplete: list(layout, &release.version) })
}

/// Lists the installed copy in the app menu. The copy itself works if this
/// fails: that is returned as a warning to show, with how to retry.
fn list(layout: &Layout, version: &str) -> Option<String> {
    install_entry(layout)
        .err()
        .map(|error| tf("{app} {version} is installed, but it couldn't be added to your app menu ({error}). Run `{command}` to try again.", &[("app", &NAME), ("version", &version), ("error", &error), ("command", &"mandara update playhead apply")]))
}

/// Writes the installed copy's desktop entry and icon again (`mandara
/// update playhead apply` when Playhead is up to date): `Ok` holds a
/// warning, as [`ApplyReport::incomplete`] does.
pub fn repair(layout: &Layout) -> Result<Option<String>, String> {
    let _lock = APP.lock(&layout.parent(), &layout.dir)?;
    Ok(layout.installed().and_then(|version| list(layout, &version)))
}

/// The desktop entry and icon in the data folder, from the installed copy.
/// An entry that starts another copy, still there, is kept as it is; so is
/// one that can't be read, which is said.
fn install_entry(layout: &Layout) -> Result<(), String> {
    let program = quoted(&layout.binary()).ok_or_else(|| tf("{app} can't be started from {path}", &[("app", &NAME), ("path", &layout.binary().display())]))?;
    let dest = layout.entry();
    if starts(&dest, &layout.binary()).map_err(|e| format!("{}: {e}", dest.display()))? == Starts::Another {
        tracing::info!("Playhead: keeping {}, which starts another copy", dest.display());
        return Ok(());
    }
    write_file(&dest, entry(&program).as_bytes())?;
    if let Ok(icon) = fs::read(layout.dir.join(TARBALL_ICON)) {
        write_file(&layout.icon(), &icon)?;
    }
    Ok(())
}

/// Removes Mandara's copy of Playhead, its desktop entry and its icon (only
/// on request: never as a side effect of switching it off). A folder there
/// that isn't Mandara's copy is left alone. Your library and settings stay.
pub fn remove(layout: &Layout) -> Result<(), String> {
    let parent = layout.parent();
    let _lock = APP.lock(&parent, &layout.dir)?;
    if !APP.owns(&layout.dir) {
        return Err(tf("Mandara hasn't installed {app}", &[("app", &NAME)]));
    }
    let entry = layout.entry();
    if starts(&entry, &layout.binary()).is_ok_and(|s| s == Starts::Ours) {
        fs::remove_file(&entry).map_err(|e| format!("{}: {e}", entry.display()))?;
        let icon = layout.icon();
        if fs::read(&icon).ok().is_some_and(|bytes| fs::read(layout.dir.join(TARBALL_ICON)).ok().as_deref() == Some(bytes.as_slice())) {
            let _ = fs::remove_file(&icon);
        }
    }
    // Renamed aside first, so a half-removed folder is never taken for an
    // install.
    let work = WorkDir::new(&parent, APP.work_prefixes[2])?;
    fs::rename(&layout.dir, work.path().join(PREVIOUS)).map_err(|e| format!("{}: {e}", layout.dir.display()))?;
    APP.forget_check();
    Ok(())
}

#[cfg(test)]
mod tests;
