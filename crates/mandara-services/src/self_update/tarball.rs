//! What Mandara's copies of plain tarball apps share: Playhead
//! ([`super::playhead`]) and con ([`super::con`]). Each says what it is in a
//! [`TarballApp`]; from there on they are treated alike:
//!
//! 1. **Checked against its checksums.** They aren't signed, so they and the
//!    tarball are only taken over https.
//! 2. **Its own folder** in Mandara's data folder, made and replaced as the
//!    other apps' ([`super::bundled`]). What you keep in the app is the
//!    app's own and stays when the copy is updated or removed.
//! 3. **In the app menu**, with the entry of [`TarballApp::entry`]. The
//!    entry is Mandara's copy's while it starts that copy ([`starts`]):
//!    Playhead writes its entry again at every launch, so a mark of
//!    Mandara's in it wouldn't last.

use std::fs;
use std::os::unix::fs::MetadataExt as _;
use std::path::{Path, PathBuf};

use mandara_i18n::{t, tf};

use super::bundled::{App, Limits, PREVIOUS, Status, Update, WorkDir, check_program, download, other_program, seal, secure, swap, sync_dir, sync_filesystem, top_folder, unpack, verify_file, write_file};
use super::{ApplyReport, Method, Progress, fetch};

/// Largest checksum file read.
const MAX_SUMS_BYTES: u64 = 1 << 20;

/// An app whose release is one tarball: its program, its icon, nothing else
/// to set up.
pub struct TarballApp {
    pub app: App,
    /// Its word in `mandara update`.
    pub key: &'static str,
    /// Mandara's copy, below the data folder.
    pub dir: &'static str,
    /// The program's name where a package puts it on PATH.
    pub packaged_program: &'static str,
    /// Its desktop entry's file name.
    pub desktop_entry: &'static str,
    /// The icon, in the tarball and below the data folder.
    pub tarball_icon: &'static str,
    pub icon: &'static str,
    /// The desktop entry of the copy in a [`Layout`].
    pub entry: fn(&Layout) -> Result<String, String>,
    /// Largest tarball downloaded.
    pub max_archive_bytes: u64,
    /// What extraction accepts.
    pub limits: Limits,
}

/// Where Mandara keeps its copy, and where its desktop entry goes.
#[derive(Clone)]
pub struct Layout {
    pub spec: &'static TarballApp,
    /// `~/.local/share/mandara/apps/<app>`.
    pub dir: PathBuf,
    /// `~/.local/share` (`$XDG_DATA_HOME`).
    pub data_home: PathBuf,
}

impl Layout {
    /// The user's.
    pub fn current(spec: &'static TarballApp) -> Layout {
        Layout::under(spec, &mandara_config::paths::data_home())
    }

    /// Below the data folder `data_home`.
    pub fn under(spec: &'static TarballApp, data_home: &Path) -> Layout {
        Layout { spec, dir: data_home.join(spec.dir), data_home: data_home.to_path_buf() }
    }

    /// The folder holding [`Layout::dir`] (staging, the swap and the lock
    /// happen there, on the same filesystem).
    pub(super) fn parent(&self) -> PathBuf {
        self.dir.parent().map(Path::to_path_buf).unwrap_or_else(|| self.data_home.clone())
    }

    /// The installed program.
    pub fn binary(&self) -> PathBuf {
        self.dir.join(self.spec.app.binary)
    }

    pub(super) fn entry(&self) -> PathBuf {
        self.data_home.join("applications").join(self.spec.desktop_entry)
    }

    pub(super) fn icon(&self) -> PathBuf {
        self.data_home.join(self.spec.icon)
    }

    /// The installed release's version, when Mandara installed it.
    pub fn installed(&self) -> Option<String> {
        self.spec.app.installed(&self.dir)
    }
}

/// The status for the app's switch at `enabled` (reads the disk and may ask
/// the package manager who owns Mandara: call it off the UI thread).
pub fn status(spec: &'static TarballApp, supported: bool, enabled: bool) -> Status {
    let layout = Layout::current(spec);
    spec.app.status(&layout.dir, enabled, supported, |data_dirs| other_copy(&layout, std::env::var_os("PATH").as_deref(), data_dirs))
}

/// A copy Mandara didn't install: the program on `path_var` (or in a system
/// bin folder), a system desktop entry in `data_dirs`, or your own entry
/// when it starts another copy (an AppImage, a tarball of yours, the app's
/// own installer; one left by a copy since deleted counts for nothing).
pub fn other_copy(layout: &Layout, path_var: Option<&std::ffi::OsStr>, data_dirs: &[PathBuf]) -> Option<PathBuf> {
    let spec = layout.spec;
    other_program(spec.packaged_program, &layout.dir, path_var).or_else(|| data_dirs.iter().map(|d| d.join("applications").join(spec.desktop_entry)).find(|p| p.is_file())).or_else(|| {
        let own = layout.entry();
        (starts(&own, &layout.binary()).unwrap_or(Starts::Another) == Starts::Another).then_some(own)
    })
}

/// Whose program a desktop entry starts.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Starts {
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
pub(super) fn starts(path: &Path, program: &Path) -> std::io::Result<Starts> {
    let text = match fs::read_to_string(path) {
        Ok(text) => text,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(Starts::Nothing),
        Err(e) => return Err(e),
    };
    let exec = without_env(text.lines().find_map(|l| l.strip_prefix("Exec=")).unwrap_or_default().trim());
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

/// An `Exec` line without the variables `env` sets for its program. An
/// option of `env` stays: it can change what is started.
pub(super) fn without_env(exec: &str) -> &str {
    let Some(mut rest) = exec.strip_prefix("env ") else { return exec };
    let sets = |word: &str| word.split_once('=').is_some_and(|(name, value)| !name.is_empty() && name.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'_') && !value.contains('"'));
    loop {
        rest = rest.trim_start();
        match rest.split_once(' ') {
            Some((word, after)) if sets(word) => rest = after,
            _ => return rest,
        }
    }
}

/// The program of an `Exec` line: its first argument, with the file's
/// string escapes, the quoting and `%%` undone (what [`quoted`] writes).
/// `None` when it can't be told (an open quote, a field code).
pub(super) fn first_word(exec: &str) -> Option<String> {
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

/// `path` for an `Exec` line: always in quotes, escaped by the
/// Desktop Entry spec's rules. `None` for a path no entry can hold.
pub(super) fn quoted(path: &Path) -> Option<String> {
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

/// Installs or updates the app to `u`'s release: its checksums, then
/// the tarball against it. Any failure keeps the installed copy. Refused
/// when the copy isn't the one the check saw any more (removed or updated
/// elsewhere since), and when the folder isn't Mandara's to replace.
pub fn apply(u: &Update, layout: &Layout, progress: &dyn Fn(Progress)) -> Result<ApplyReport, String> {
    let (spec, release) = (layout.spec, &u.release);
    let app = &spec.app;
    if !u.available {
        return Err(tf("{app} {version} is already installed", &[("app", &app.name), ("version", &release.version)]));
    }
    // Held from the download to the swap: one install at a time.
    let parent = layout.parent();
    let _lock = app.lock(&parent, &layout.dir)?;
    if fs::symlink_metadata(&layout.dir).is_ok() && !app.owns(&layout.dir) {
        return Err(tf("{path} holds files Mandara didn't put there, so {app} wasn't installed", &[("app", &app.name), ("path", &layout.dir.display())]));
    }
    if layout.installed() != u.installed {
        return Err(tf("{app} changed since the last check. Check for updates again.", &[("app", &app.name)]));
    }
    // Its checksums aren't signed: they and the tarball come over https.
    secure(&release.sums_url)?;
    secure(&release.archive.url)?;
    let work = WorkDir::new(&parent, app.work_prefixes[0])?;
    progress(Progress::Step(t("Checking the download…").to_string()));
    let sums = String::from_utf8_lossy(&fetch::get(&release.sums_url, MAX_SUMS_BYTES, &|_| {}).map_err(String::from)?).into_owned();
    let asset = &release.archive;
    progress(Progress::Step(tf("Downloading {app} {version} ({size})…", &[("app", &app.name), ("version", &release.version), ("size", &super::human_size(asset.size))])));
    let path = work.path().join(&asset.file);
    let downloaded = download(app, asset, &path, spec.max_archive_bytes, progress).map_err(|(e, _)| e)?;
    verify_file(app, &path, &sums, &asset.file)?;
    progress(Progress::Step(tf("Installing {app}…", &[("app", &app.name)])));
    let tree = work.path().join("tree");
    unpack(app, &path, &tree, &spec.limits)?;
    let root = top_folder(&tree)?;
    check_program(app, &root)?;
    seal(app, &root, &release.tag, &sync_filesystem)?;
    swap(&root, &layout.dir, work.path())?;
    sync_dir(&parent);
    app.forget_check();
    Ok(ApplyReport { method: Method::Full, version: release.version.clone(), downloaded, full_size: asset.size, fallback: None, dry_run: false, companions: Vec::new(), incomplete: list(layout, &release.version) })
}

/// Lists the installed copy in the app menu. The copy itself works if this
/// fails: that is returned as a warning to show, with how to retry.
fn list(layout: &Layout, version: &str) -> Option<String> {
    let command = format!("mandara update {} apply", layout.spec.key);
    install_entry(layout)
        .err()
        .map(|error| tf("{app} {version} is installed, but it couldn't be added to your app menu ({error}). Run `{command}` to try again.", &[("app", &layout.spec.app.name), ("version", &version), ("error", &error), ("command", &command)]))
}

/// Writes the installed copy's desktop entry and icon again (`mandara
/// update <app> apply` when it is up to date): `Ok` holds a
/// warning, as [`ApplyReport::incomplete`] does.
pub fn repair(layout: &Layout) -> Result<Option<String>, String> {
    let _lock = layout.spec.app.lock(&layout.parent(), &layout.dir)?;
    Ok(layout.installed().and_then(|version| list(layout, &version)))
}

/// The desktop entry and icon in the data folder, from the installed copy.
/// An entry that starts another copy, still there, is kept as it is; so is
/// one that can't be read, which is said.
pub(super) fn install_entry(layout: &Layout) -> Result<(), String> {
    let entry = (layout.spec.entry)(layout)?;
    let dest = layout.entry();
    if starts(&dest, &layout.binary()).map_err(|e| format!("{}: {e}", dest.display()))? == Starts::Another {
        tracing::info!("{}: keeping {}, which starts another copy", layout.spec.app.name, dest.display());
        return Ok(());
    }
    write_file(&dest, entry.as_bytes())?;
    if let Ok(icon) = fs::read(layout.dir.join(layout.spec.tarball_icon)) {
        write_file(&layout.icon(), &icon)?;
    }
    Ok(())
}

/// Removes Mandara's copy, its desktop entry and its icon (only
/// on request: never as a side effect of switching it off). A folder there
/// that isn't Mandara's copy is left alone. What you keep in
/// the app stays.
pub fn remove(layout: &Layout) -> Result<(), String> {
    let app = &layout.spec.app;
    let parent = layout.parent();
    let _lock = app.lock(&parent, &layout.dir)?;
    if !app.owns(&layout.dir) {
        return Err(tf("Mandara hasn't installed {app}", &[("app", &app.name)]));
    }
    let entry = layout.entry();
    if starts(&entry, &layout.binary()).is_ok_and(|s| s == Starts::Ours) {
        fs::remove_file(&entry).map_err(|e| format!("{}: {e}", entry.display()))?;
        let icon = layout.icon();
        if fs::read(&icon).ok().is_some_and(|bytes| fs::read(layout.dir.join(layout.spec.tarball_icon)).ok().as_deref() == Some(bytes.as_slice())) {
            let _ = fs::remove_file(&icon);
        }
    }
    // Renamed aside first, so a half-removed folder is never taken for an
    // install.
    let work = WorkDir::new(&parent, app.work_prefixes[2])?;
    fs::rename(&layout.dir, work.path().join(PREVIOUS)).map_err(|e| format!("{}: {e}", layout.dir.display()))?;
    app.forget_check();
    Ok(())
}

/// The copy's program as [`quoted`], or why no entry can start it.
pub(super) fn quoted_program(layout: &Layout) -> Result<String, String> {
    quoted(&layout.binary()).ok_or_else(|| tf("{app} can't be started from {path}", &[("app", &layout.spec.app.name), ("path", &layout.binary().display())]))
}
