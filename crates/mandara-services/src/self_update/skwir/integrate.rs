//! What a home-folder skwir needs beyond its desktop entries, as skwir's
//! author asked in skwir-org/skwir#47:
//!
//! * **The file chooser.** skwir's portal (`skwir.portal`) and its D-Bus
//!   service, with `Exec` pointing at Mandara's copy (`--portal` kept), in
//!   the data folder; both go on uninstall, as a leftover `.portal` leaves
//!   Flatpak and Snap apps with no Open or Save dialog. skwir becomes the
//!   default chooser through the portals configuration the session reads
//!   (`<desktop>-portals.conf`, else `portals.conf`): when that is the
//!   system's, Mandara writes a copy of it in `~/.config/xdg-desktop-portal`
//!   that names skwir for `FileChooser` and nothing else changed; a file of
//!   your own there is never touched. It takes effect at the next login.
//! * **`skwir` and `skw` on PATH**, as links in `~/.local/bin` to the
//!   copy's own; a file or a link of yours there stays.
//! * **The search engine.** After an update, `skwird stop` stops the
//!   engine still running the old files (only if it runs this copy's
//!   program); the next search starts the new one. skwir itself is never
//!   signalled: it tells the user it was updated and restarts on request.
//!
//! Every file Mandara writes carries [`MARK`] on its first line and the
//! SHA-256 of what follows on its second, and only such a file, unedited,
//! is replaced or removed: one you changed is yours from then on.

use std::fs;
use std::os::unix::fs::symlink;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::time::{Duration, Instant};

use super::Layout;

/// The first line of every file Mandara writes for skwir.
pub const MARK: &str = "# Written by Mandara for its copy of skwir (X-Mandara-Bundled=skwir)";
/// skwir's portal description, in [`PORTALS`] below the tarball's
/// `usr/share` and below the data folder.
pub const PORTAL: &str = "skwir.portal";
pub const PORTALS: &str = "xdg-desktop-portal/portals";
/// skwir's portal service, in [`SERVICES`].
pub const PORTAL_SERVICE: &str = "org.freedesktop.impl.portal.desktop.skwir.service";
pub const SERVICES: &str = "dbus-1/services";
/// The links put on PATH, each to the copy's own link of the same name.
pub const LINKS: [&str; 2] = ["skwir", "skw"];
/// skwir's search engine, below the copy's top.
const DAEMONS: [&str; 2] = ["usr/bin/skwird", "bin/skwird"];
/// How long `skwird stop` may take.
const STOP_TIMEOUT: Duration = Duration::from_secs(15);
const STOP_POLL: Duration = Duration::from_millis(50);
/// The portals configuration's folder, below each configuration and data
/// folder.
const PORTALS_DIR: &str = "xdg-desktop-portal";
const PORTALS_CONF: &str = "portals.conf";
const PREFERRED: &str = "[preferred]";
/// The key that picks the file chooser.
pub const FILE_CHOOSER: &str = "org.freedesktop.impl.portal.FileChooser";
/// The file chooser's name in the portals configuration.
const CHOOSER: &str = "skwir";
/// The system folders xdg-desktop-portal reads after `$XDG_CONFIG_DIRS` and
/// after `$XDG_DATA_DIRS`.
const SYSTEM: [&str; 2] = ["/etc", "/usr/share"];

/// Where the session reads its portals configuration.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Portals {
    /// `$XDG_CURRENT_DESKTOP`, its names lowercased, in order.
    pub desktops: Vec<String>,
    /// `$XDG_CONFIG_HOME`.
    pub config_home: PathBuf,
    /// `$XDG_CONFIG_DIRS`.
    pub config_dirs: Vec<PathBuf>,
    /// `$XDG_DATA_DIRS`.
    pub data_dirs: Vec<PathBuf>,
    /// The system's configuration and data folders, read after the two
    /// lists above (`/etc`, `/usr/share`).
    pub system: [PathBuf; 2],
}

impl Portals {
    /// The session's.
    pub fn current() -> Portals {
        let list = |var: &str, default: &str| -> Vec<PathBuf> {
            let value = std::env::var(var).ok().filter(|v| !v.trim().is_empty()).unwrap_or_else(|| default.to_string());
            std::env::split_paths(&value).filter(|p| p.is_absolute()).collect()
        };
        let desktops = std::env::var("XDG_CURRENT_DESKTOP").unwrap_or_default().split(':').map(|d| d.trim().to_ascii_lowercase()).filter(|d| !d.is_empty() && !d.contains('/')).collect();
        let config_home = mandara_config::paths::config_dir().parent().map(Path::to_path_buf).unwrap_or_default();
        Portals { desktops, config_home, config_dirs: list("XDG_CONFIG_DIRS", "/etc/xdg"), data_dirs: list("XDG_DATA_DIRS", super::DEFAULT_DATA_DIRS), system: SYSTEM.map(PathBuf::from) }
    }

    /// The folders xdg-desktop-portal reads, in order, `data_home` after
    /// the configuration folders.
    fn folders(&self, data_home: &Path) -> Vec<PathBuf> {
        let mut dirs = vec![self.config_home.clone()];
        dirs.extend(self.config_dirs.iter().cloned());
        dirs.push(self.system[0].clone());
        dirs.push(data_home.to_path_buf());
        dirs.extend(self.data_dirs.iter().cloned());
        dirs.push(self.system[1].clone());
        let mut folders: Vec<PathBuf> = Vec::with_capacity(dirs.len());
        for dir in dirs.into_iter().map(|d| d.join(PORTALS_DIR)) {
            if !folders.contains(&dir) {
                folders.push(dir);
            }
        }
        folders
    }

    /// The file names tried in each folder: one per desktop, then
    /// [`PORTALS_CONF`].
    fn names(&self) -> impl Iterator<Item = String> + '_ {
        self.desktops.iter().map(|d| format!("{d}-{PORTALS_CONF}")).chain(std::iter::once(PORTALS_CONF.to_string()))
    }

    /// The configuration the session reads, skipping `skip`.
    fn read_by_session(&self, data_home: &Path, skip: Option<&Path>) -> Option<PathBuf> {
        for dir in self.folders(data_home) {
            if let Some(path) = self.names().map(|name| dir.join(name)).find(|p| Some(p.as_path()) != skip && p.is_file()) {
                return Some(path);
            }
        }
        None
    }
}

/// Whether the file at `path` is one Mandara wrote for skwir.
fn ours(path: &Path) -> bool {
    let Ok(text) = fs::read_to_string(path) else { return false };
    let Some((mark, rest)) = text.split_once('\n') else { return false };
    let Some((sum, body)) = rest.split_once('\n') else { return false };
    mark == MARK && sum.strip_prefix(SUM).is_some_and(|sum| sum == crate::boot::sha256_hex(body.as_bytes()))
}

/// The second line's start: the SHA-256 of the body follows.
const SUM: &str = "# sha256 ";

/// `body` as Mandara writes it: [`MARK`], the body's SHA-256, the body.
fn marked(body: &str) -> String {
    format!("{MARK}\n{SUM}{}\n{body}", crate::boot::sha256_hex(body.as_bytes()))
}

/// Writes `body` (after [`MARK`]) to `path`, unless a file Mandara didn't
/// write is there: `Ok(false)` then, nothing written.
fn write_marked(path: &Path, body: &str) -> Result<bool, String> {
    if fs::symlink_metadata(path).is_ok() && !ours(path) {
        tracing::info!("skwir: keeping {}, which Mandara didn't write", path.display());
        return Ok(false);
    }
    super::write_file(path, marked(body).as_bytes()).map(|()| true)
}

/// Removes `path` when Mandara wrote it and it wasn't edited since.
fn remove_marked(path: &Path) -> Result<(), String> {
    if fs::symlink_metadata(path).is_ok_and(|m| m.is_file()) && ours(path) {
        fs::remove_file(path).map_err(|e| format!("{}: {e}", path.display()))?;
    }
    Ok(())
}

/// `path` as the first word of a D-Bus service's `Exec`: as it is when
/// plain, else single-quoted (the shell rules dbus-daemon and dbus-broker
/// both follow). `None` for a path no service file can hold.
pub fn service_word(path: &Path) -> Option<String> {
    let text = path.to_str()?;
    if text.chars().any(char::is_control) {
        return None;
    }
    if text.chars().all(|c| c.is_ascii_alphanumeric() || "/._+-,:@".contains(c)) {
        return Some(text.to_string());
    }
    Some(format!("'{}'", text.replace('\'', r"'\''")))
}

/// skwir's portal service `text` with `Exec` running `program` (a
/// [`service_word`]), its arguments kept.
pub fn bundled_service(text: &str, program: &str) -> String {
    let mut out = String::with_capacity(text.len() + program.len());
    for line in text.lines() {
        match line.split_once('=') {
            Some((key, value)) if key.trim() == "Exec" => {
                let value = value.trim_start();
                let rest = value.split_once(' ').map_or("", |(_, rest)| rest);
                out.push_str("Exec=");
                out.push_str(program);
                if !rest.is_empty() {
                    out.push(' ');
                    out.push_str(rest);
                }
            }
            _ => out.push_str(line),
        }
        out.push('\n');
    }
    out
}

/// `config` (a portals configuration) naming skwir as the file chooser and
/// nothing else changed: the `FileChooser` line of `[preferred]` replaced,
/// or added to it, or a `[preferred]` group added.
pub fn choosing_skwir(config: &str) -> String {
    let line = format!("{FILE_CHOOSER}={CHOOSER}");
    let mut out = String::with_capacity(config.len() + line.len() + PREFERRED.len() + 2);
    let (mut in_preferred, mut done) = (false, false);
    for text in config.lines() {
        let trimmed = text.trim();
        if trimmed.starts_with('[') {
            if in_preferred && !done {
                out.push_str(&line);
                out.push('\n');
                done = true;
            }
            in_preferred = trimmed == PREFERRED;
        } else if in_preferred && trimmed.split_once('=').is_some_and(|(key, _)| key.trim() == FILE_CHOOSER) {
            if !done {
                out.push_str(&line);
                out.push('\n');
                done = true;
            }
            continue;
        }
        out.push_str(text);
        out.push('\n');
    }
    if !done {
        if !in_preferred {
            out.push_str(PREFERRED);
            out.push('\n');
        }
        out.push_str(&line);
        out.push('\n');
    }
    out
}

/// What [`choose_skwir`] did.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Chooser {
    /// skwir is named in Mandara's copy at this path.
    Written(PathBuf),
    /// A configuration of your own (this one) is left as it is.
    Yours(PathBuf),
    /// No desktop is named and no configuration is found: nothing to copy.
    Nothing,
}

/// Makes skwir the session's file chooser (see the module docs).
pub fn choose_skwir(portals: &Portals, data_home: &Path) -> Result<Chooser, String> {
    let read = portals.read_by_session(data_home, None);
    let base = match &read {
        // Mandara's copy: written again from what it shadows (that may have
        // changed since), unless you edited it.
        Some(path) if ours(path) => portals.read_by_session(data_home, Some(path)),
        Some(path) if path.starts_with(&portals.config_home) => return Ok(Chooser::Yours(path.clone())),
        other => other.clone(),
    };
    let (name, body) = match base {
        Some(base) => {
            // A generic `portals.conf` is copied for this desktop only: in
            // your configuration folder it would also override what other
            // desktops read.
            let name = match (base.file_name().and_then(|n| n.to_str()), portals.desktops.first()) {
                (Some(PORTALS_CONF), Some(desktop)) => format!("{desktop}-{PORTALS_CONF}"),
                (Some(name), _) => name.to_string(),
                (None, _) => PORTALS_CONF.to_string(),
            };
            (name, choosing_skwir(&fs::read_to_string(&base).map_err(|e| format!("{}: {e}", base.display()))?))
        }
        None => match portals.desktops.first() {
            // No configuration: any portal answers, skwir the file chooser.
            Some(desktop) => (format!("{desktop}-{PORTALS_CONF}"), format!("{PREFERRED}\ndefault=*\n{FILE_CHOOSER}={CHOOSER}\n")),
            None => return Ok(Chooser::Nothing),
        },
    };
    let path = portals.config_home.join(PORTALS_DIR).join(name);
    if let Some(read) = read.filter(|r| ours(r) && r != &path) {
        remove_marked(&read)?;
    }
    Ok(if write_marked(&path, &body)? { Chooser::Written(path) } else { Chooser::Yours(path) })
}

/// Takes Mandara's file chooser choice back: its copies of the portals
/// configuration go, for every desktop (the session may be another than
/// the one they were written in). Every copy is tried; the first error is
/// said.
pub fn unchoose_skwir(portals: &Portals) -> Result<(), String> {
    let dir = portals.config_home.join(PORTALS_DIR);
    let entries = match fs::read_dir(&dir) {
        Ok(entries) => entries,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(()),
        // A folder that can't be listed may still hold a copy the session
        // reads: not taken back, so said.
        Err(e) => return Err(format!("{}: {e}", dir.display())),
    };
    let mut first = Ok(());
    for entry in entries {
        let removed = entry.map_err(|e| format!("{}: {e}", dir.display())).and_then(|entry| match entry.file_name().to_str() {
            Some(name) if name.ends_with(PORTALS_CONF) => remove_marked(&entry.path()),
            _ => Ok(()),
        });
        first = first.and(removed);
    }
    first
}

/// The portal, its service, the PATH links and the file chooser choice for
/// the copy in `layout` (the parts that fail are logged; the copy works
/// without them).
pub fn install(layout: &Layout, portals: &Portals) {
    match install_portal(layout) {
        Ok(true) => {}
        // Not chosen without a portal D-Bus can start: apps would be left
        // with no file dialog.
        Ok(false) => tracing::info!("skwir: its file chooser isn't registered, so it isn't chosen"),
        Err(e) => tracing::warn!("skwir: registering its file chooser: {e}"),
    }
    let registered = ours(&layout.data_home.join(SERVICES).join(PORTAL_SERVICE)) && ours(&layout.data_home.join(PORTALS).join(PORTAL));
    let chosen = if registered {
        choose_skwir(portals, &layout.data_home)
    } else {
        // Nor left chosen or published from before (a portal of yours
        // stays): both tried, the first error said. The portal goes even
        // when the choice can't: xdg-desktop-portal passes over a choice
        // whose portal is missing for its default, but a portal whose
        // service isn't Mandara's leaves apps with no file dialog.
        let chooser = unchoose_skwir(portals);
        let portal = remove_marked(&layout.data_home.join(PORTALS).join(PORTAL));
        chooser.and(portal).map(|()| Chooser::Nothing)
    };
    match chosen {
        Ok(Chooser::Written(path)) => tracing::info!("skwir: the file chooser from the next login ({})", path.display()),
        Ok(Chooser::Yours(path)) => tracing::info!("skwir: {} is yours; add {FILE_CHOOSER}={CHOOSER} to it to choose files with skwir", path.display()),
        Ok(Chooser::Nothing) => tracing::info!("skwir: no portals configuration to name it in"),
        Err(e) => tracing::warn!("skwir: choosing it as the file chooser: {e}"),
    }
    for name in LINKS {
        if let Err(e) = link(layout, name) {
            tracing::warn!("skwir: putting {name} on PATH: {e}");
        }
    }
}

/// Takes back what [`install`] did.
pub fn remove(layout: &Layout, portals: &Portals) -> Result<(), String> {
    // The choice first: when it can't go while skwir is registered, the
    // portal and its service stay with it and the copy is kept, so skwir
    // still answers. Unregistered, the portal goes anyway (see
    // [`install`]), and the first error is said.
    let portal = layout.data_home.join(PORTALS).join(PORTAL);
    let registered = ours(&layout.data_home.join(SERVICES).join(PORTAL_SERVICE)) && ours(&portal);
    if let Err(e) = unchoose_skwir(portals) {
        if !registered && let Err(portal) = remove_marked(&portal) {
            tracing::warn!("skwir: {portal}");
        }
        return Err(e);
    }
    remove_marked(&portal)?;
    remove_marked(&layout.data_home.join(SERVICES).join(PORTAL_SERVICE))?;
    for name in LINKS {
        let dest = layout.bin_home.join(name);
        // Only the link Mandara makes: one of yours into the copy stays.
        if fs::read_link(&dest).is_ok_and(|target| target == layout.dir.join(name)) {
            fs::remove_file(&dest).map_err(|e| format!("{}: {e}", dest.display()))?;
        }
    }
    Ok(())
}

/// Registers the copy's portal: its D-Bus service first, then the portal
/// only once the service is Mandara's (a portal whose service runs
/// another program, or none, leaves apps without a file dialog). `Ok`
/// says whether both are Mandara's now.
fn install_portal(layout: &Layout) -> Result<bool, String> {
    let share = layout.dir.join(super::TARBALL_SHARE);
    let (portal, service) = (share.join(PORTALS).join(PORTAL), share.join(SERVICES).join(PORTAL_SERVICE));
    let (Ok(portal_text), Ok(service_text)) = (fs::read_to_string(&portal), fs::read_to_string(&service)) else {
        return Ok(false);
    };
    let program = service_word(&layout.binary()).ok_or_else(|| format!("{}: not a path a service can run", layout.binary().display()))?;
    if !write_marked(&layout.data_home.join(SERVICES).join(PORTAL_SERVICE), &bundled_service(&service_text, &program))? {
        return Ok(false);
    }
    write_marked(&layout.data_home.join(PORTALS).join(PORTAL), &portal_text)
}

/// `~/.local/bin/<name>` linking to the copy's own `<name>`.
fn link(layout: &Layout, name: &str) -> Result<(), String> {
    let target = layout.dir.join(name);
    if fs::symlink_metadata(&target).is_err() {
        return Ok(());
    }
    let dest = layout.bin_home.join(name);
    let io = |e: std::io::Error| format!("{}: {e}", dest.display());
    match fs::read_link(&dest) {
        Ok(current) if current == target => return Ok(()),
        _ if fs::symlink_metadata(&dest).is_ok() => {
            tracing::info!("skwir: keeping {}, which Mandara didn't put there", dest.display());
            return Ok(());
        }
        _ => fs::create_dir_all(&layout.bin_home).map_err(io)?,
    }
    symlink(&target, &dest).map_err(io)
}

/// Runs the copy's `skwird stop`: the engine running this copy's old
/// program ends, and the next search starts the new one. Waits at most
/// [`STOP_TIMEOUT`]; failures are logged.
pub fn stop_daemon(dir: &Path) {
    let Some(program) = DAEMONS.iter().map(|rel| dir.join(rel)).find(|p| fs::symlink_metadata(p).is_ok_and(|m| m.is_file())) else { return };
    let mut child = match Command::new(&program).arg("stop").stdin(Stdio::null()).stdout(Stdio::null()).stderr(Stdio::null()).spawn() {
        Ok(child) => child,
        Err(e) => return tracing::warn!("skwir: {} stop: {e}", program.display()),
    };
    let started = Instant::now();
    loop {
        match child.try_wait() {
            Ok(Some(status)) if status.success() => return,
            Ok(Some(status)) => return tracing::info!("skwir: {} stop: {status}", program.display()),
            Ok(None) if started.elapsed() < STOP_TIMEOUT => std::thread::sleep(STOP_POLL),
            Ok(None) => {
                let _ = child.kill();
                let _ = child.wait();
                return tracing::warn!("skwir: {} stop took longer than {}s", program.display(), STOP_TIMEOUT.as_secs());
            }
            Err(e) => return tracing::warn!("skwir: {} stop: {e}", program.display()),
        }
    }
}

#[cfg(test)]
mod tests {
    use std::os::unix::fs::PermissionsExt as _;

    use super::*;

    const SERVICE: &str = "[D-BUS Service]\nName=org.freedesktop.impl.portal.desktop.skwir\nExec=/usr/bin/skwir --portal\n";
    const PORTAL_TEXT: &str = "[portal]\nDBusName=org.freedesktop.impl.portal.desktop.skwir\nInterfaces=org.freedesktop.impl.portal.FileChooser;\n";

    fn put(path: &Path, text: &str) {
        fs::create_dir_all(path.parent().unwrap()).unwrap();
        fs::write(path, text).unwrap();
    }

    /// A layout below `root` with a copy that carries the portal files.
    fn installed(root: &Path) -> Layout {
        let layout = Layout { portals: Portals { desktops: vec!["mango".into()], ..Layout::under(&root.join("data")).portals }, ..Layout::under(&root.join("data")) };
        let share = layout.dir.join(super::super::TARBALL_SHARE);
        put(&share.join(PORTALS).join(PORTAL), PORTAL_TEXT);
        put(&share.join(SERVICES).join(PORTAL_SERVICE), SERVICE);
        put(&layout.dir.join("usr/bin/skwir"), "\x7fELF");
        for name in LINKS {
            symlink("usr/bin/skwir", layout.dir.join(name)).unwrap();
        }
        layout
    }

    #[test]
    fn the_service_runs_the_copy_with_its_arguments_kept() {
        assert_eq!(service_word(Path::new("/home/u/.local/share/mandara/apps/skwir/usr/bin/skwir")).as_deref(), Some("/home/u/.local/share/mandara/apps/skwir/usr/bin/skwir"));
        assert_eq!(service_word(Path::new("/home/Jo Doe/it's/skwir")).as_deref(), Some(r"'/home/Jo Doe/it'\''s/skwir'"));
        assert_eq!(service_word(Path::new("/home/u\n/skwir")), None);
        let out = bundled_service(SERVICE, "/opt/x/skwir");
        assert_eq!(out, "[D-BUS Service]\nName=org.freedesktop.impl.portal.desktop.skwir\nExec=/opt/x/skwir --portal\n");
        assert_eq!(bundled_service("Exec=skwir\n", "/x"), "Exec=/x\n", "no arguments, none added");
    }

    #[test]
    fn choosing_skwir_changes_only_the_file_chooser() {
        let line = format!("{FILE_CHOOSER}={CHOOSER}");
        assert_eq!(choosing_skwir(""), format!("{PREFERRED}\n{line}\n"));
        assert_eq!(choosing_skwir("[preferred]\ndefault=gtk\n"), format!("[preferred]\ndefault=gtk\n{line}\n"));
        assert_eq!(
            choosing_skwir("# mine\n[preferred]\ndefault=gnome;gtk\norg.freedesktop.impl.portal.FileChooser = gtk\norg.freedesktop.impl.portal.Screenshot=wlr\n[other]\nx=1\n"),
            format!("# mine\n[preferred]\ndefault=gnome;gtk\n{line}\norg.freedesktop.impl.portal.Screenshot=wlr\n[other]\nx=1\n")
        );
        assert_eq!(choosing_skwir("[other]\nx=1\n[preferred]\ndefault=wlr\n[last]\n"), format!("[other]\nx=1\n[preferred]\ndefault=wlr\n{line}\n[last]\n"));
        assert_eq!(choosing_skwir("[other]\nx=1\n"), format!("[other]\nx=1\n{PREFERRED}\n{line}\n"));
    }

    #[test]
    fn the_file_chooser_copies_the_configuration_the_session_reads() {
        let tmp = tempfile::tempdir().unwrap();
        let root = tmp.path();
        let data_home = root.join("data");
        let portals = Portals { desktops: vec!["mango".into(), "wlroots".into()], config_home: root.join("config"), config_dirs: vec![root.join("xdg")], data_dirs: vec![root.join("share")], system: [root.join("etc"), root.join("usr/share")] };
        let mine = root.join("config").join(PORTALS_DIR);

        // No configuration anywhere: one naming skwir, other portals as any.
        assert_eq!(choose_skwir(&portals, &data_home), Ok(Chooser::Written(mine.join("mango-portals.conf"))));
        assert!(fs::read_to_string(mine.join("mango-portals.conf")).unwrap().ends_with("default=*\norg.freedesktop.impl.portal.FileChooser=skwir\n"));
        assert_eq!(choose_skwir(&portals, &data_home), Ok(Chooser::Written(mine.join("mango-portals.conf"))), "Mandara's own copy is written again");
        unchoose_skwir(&Portals { desktops: vec!["niri".into()], ..portals.clone() }).unwrap();
        assert_eq!(fs::read_dir(&mine).unwrap().count(), 0);
        assert_eq!(choose_skwir(&Portals { desktops: Vec::new(), ..portals.clone() }, &data_home), Ok(Chooser::Nothing));

        // The system's is copied, under its own name, and the first found wins.
        put(&root.join("usr/share").join(PORTALS_DIR).join("mango-portals.conf"), "[preferred]\ndefault=wlr\n");
        put(&root.join("share").join(PORTALS_DIR).join("wlroots-portals.conf"), "[preferred]\ndefault=gtk\n");
        assert_eq!(choose_skwir(&portals, &data_home), Ok(Chooser::Written(mine.join("wlroots-portals.conf"))));
        let copy = fs::read_to_string(mine.join("wlroots-portals.conf")).unwrap();
        assert_eq!(copy, marked(&format!("[preferred]\ndefault=gtk\n{FILE_CHOOSER}=skwir\n")));

        // A configuration higher up appears: Mandara's copy follows it.
        put(&root.join("etc").join(PORTALS_DIR).join("portals.conf"), "[preferred]\ndefault=hyprland\n");
        // The session would read /etc's now: copied for this desktop only.
        assert_eq!(choose_skwir(&portals, &data_home), Ok(Chooser::Written(mine.join("mango-portals.conf"))));
        assert!(!mine.join("wlroots-portals.conf").exists(), "the copy it replaces goes");
        assert!(fs::read_to_string(mine.join("mango-portals.conf")).unwrap().contains("default=hyprland\n"));
        assert_eq!(choose_skwir(&Portals { desktops: Vec::new(), ..portals.clone() }, &data_home), Ok(Chooser::Written(mine.join("portals.conf"))), "no desktop named: the generic name");
        fs::remove_file(mine.join("portals.conf")).unwrap();
        put(&root.join("xdg").join(PORTALS_DIR).join("mango-portals.conf"), "[preferred]\ndefault=kde\n");
        assert_eq!(choose_skwir(&portals, &data_home), Ok(Chooser::Written(mine.join("mango-portals.conf"))));
        assert!(!mine.join("portals.conf").exists());
        assert!(fs::read_to_string(mine.join("mango-portals.conf")).unwrap().contains("default=kde\n"));

        // Edited by you, or yours from the start: never touched.
        put(&mine.join("mango-portals.conf"), "[preferred]\ndefault=kde\n");
        assert_eq!(choose_skwir(&portals, &data_home), Ok(Chooser::Yours(mine.join("mango-portals.conf"))));
        unchoose_skwir(&portals).unwrap();
        assert_eq!(fs::read_to_string(mine.join("mango-portals.conf")).unwrap(), "[preferred]\ndefault=kde\n");
    }

    #[test]
    fn install_registers_the_portal_and_links_and_remove_takes_them_back() {
        let tmp = tempfile::tempdir().unwrap();
        let layout = installed(tmp.path());
        let (portal, service) = (layout.data_home.join(PORTALS).join(PORTAL), layout.data_home.join(SERVICES).join(PORTAL_SERVICE));
        // Yours already: kept.
        let yours = layout.bin_home.join("skw");
        put(&yours, "my own skw");
        install(&layout, &layout.portals);
        assert_eq!(fs::read_to_string(&portal).unwrap(), marked(PORTAL_TEXT));
        assert!(fs::read_to_string(&service).unwrap().contains(&format!("\nExec={} --portal\n", layout.binary().display())));
        assert_eq!(fs::read_link(layout.bin_home.join("skwir")).unwrap(), layout.dir.join("skwir"));
        assert_eq!(fs::read_to_string(&yours).unwrap(), "my own skw");
        let conf = layout.portals.config_home.join(PORTALS_DIR).join("mango-portals.conf");
        assert!(fs::read_to_string(&conf).unwrap().contains("FileChooser=skwir"));
        install(&layout, &layout.portals);
        assert_eq!(fs::read_link(layout.bin_home.join("skwir")).unwrap(), layout.dir.join("skwir"), "again: the same");

        // A service file of yours is never replaced, and while it's there
        // skwir is neither registered nor chosen: Mandara's portal from
        // before is withdrawn.
        fs::remove_file(&service).unwrap();
        put(&service, SERVICE);
        assert!(ours(&portal) && conf.exists());
        install(&layout, &layout.portals);
        assert_eq!(fs::read_to_string(&service).unwrap(), SERVICE);
        assert!(!portal.exists() && !conf.exists(), "no portal without Mandara's service, and none chosen");
        // A portal of yours stays, though.
        put(&portal, "my portal");
        install(&layout, &layout.portals);
        assert_eq!(fs::read_to_string(&portal).unwrap(), "my portal");
        fs::remove_file(&portal).unwrap();

        remove(&layout, &layout.portals).unwrap();
        assert!(!portal.exists() && !conf.exists() && fs::symlink_metadata(layout.bin_home.join("skwir")).is_err());
        assert_eq!(fs::read_to_string(&service).unwrap(), SERVICE, "yours stays");
        assert_eq!(fs::read_to_string(&yours).unwrap(), "my own skw");
    }

    #[test]
    fn a_choice_that_cant_be_taken_back_keeps_skwir_whole_or_falls_back() {
        let tmp = tempfile::tempdir().unwrap();
        let layout = installed(tmp.path());
        let (portal, service) = (layout.data_home.join(PORTALS).join(PORTAL), layout.data_home.join(SERVICES).join(PORTAL_SERVICE));
        install(&layout, &layout.portals);
        let dir = layout.portals.config_home.join(PORTALS_DIR);
        let conf = dir.join("mango-portals.conf");
        assert!(ours(&portal) && ours(&conf));
        fs::set_permissions(&dir, fs::Permissions::from_mode(0o555)).unwrap();
        if fs::write(dir.join("probe"), "").is_ok() {
            // Root ignores the folder's permissions: nothing to show.
            fs::set_permissions(&dir, fs::Permissions::from_mode(0o755)).unwrap();
            return;
        }
        // Removing it stops at the choice: portal, service and choice all
        // stay, so skwir still answers.
        assert!(remove(&layout, &layout.portals).is_err());
        assert!(ours(&conf) && ours(&portal) && ours(&service));
        // Unregistered with the choice stuck: the portal goes anyway (a
        // choice without its portal falls back to the default one; a
        // portal without Mandara's service answers nothing).
        fs::remove_file(&service).unwrap();
        put(&service, SERVICE);
        install(&layout, &layout.portals);
        assert!(ours(&conf) && !portal.exists());

        fs::set_permissions(&dir, fs::Permissions::from_mode(0o755)).unwrap();
        install(&layout, &layout.portals);
        assert!(!conf.exists() && !portal.exists(), "taken back once it can be");
    }

    #[test]
    fn an_edited_copy_is_yours_from_then_on() {
        let tmp = tempfile::tempdir().unwrap();
        let layout = installed(tmp.path());
        install(&layout, &layout.portals);
        let conf = layout.portals.config_home.join(PORTALS_DIR).join("mango-portals.conf");
        let edited = fs::read_to_string(&conf).unwrap().replace("default=*", "default=kde");
        fs::write(&conf, &edited).unwrap();
        assert!(!ours(&conf), "the mark stays, the sum no longer matches");
        install(&layout, &layout.portals);
        assert_eq!(fs::read_to_string(&conf).unwrap(), edited, "not written again");
        remove(&layout, &layout.portals).unwrap();
        assert_eq!(fs::read_to_string(&conf).unwrap(), edited, "nor removed");
    }

    #[test]
    fn a_link_of_yours_into_the_copy_stays() {
        let tmp = tempfile::tempdir().unwrap();
        let layout = installed(tmp.path());
        fs::create_dir_all(&layout.bin_home).unwrap();
        let mine = layout.dir.join("usr/bin/skwir");
        symlink(&mine, layout.bin_home.join("skw")).unwrap();
        install(&layout, &layout.portals);
        assert_eq!(fs::read_link(layout.bin_home.join("skw")).unwrap(), mine);
        remove(&layout, &layout.portals).unwrap();
        assert_eq!(fs::read_link(layout.bin_home.join("skw")).unwrap(), mine);
        assert!(fs::symlink_metadata(layout.bin_home.join("skwir")).is_err(), "Mandara's own goes");
    }

    #[test]
    fn a_portals_folder_that_cant_be_listed_is_said() {
        let tmp = tempfile::tempdir().unwrap();
        let layout = installed(tmp.path());
        install(&layout, &layout.portals);
        let dir = layout.portals.config_home.join(PORTALS_DIR);
        fs::set_permissions(&dir, fs::Permissions::from_mode(0o311)).unwrap();
        let listed = fs::read_dir(&dir).is_ok();
        let result = unchoose_skwir(&layout.portals);
        fs::set_permissions(&dir, fs::Permissions::from_mode(0o755)).unwrap();
        if listed {
            // Root lists it anyway: nothing to show.
            return;
        }
        assert!(result.is_err(), "a copy the session may read isn't known to be gone");
    }

    #[test]
    fn a_link_to_another_skwir_stays() {
        let tmp = tempfile::tempdir().unwrap();
        let layout = installed(tmp.path());
        fs::create_dir_all(&layout.bin_home).unwrap();
        symlink("/usr/bin/skwir", layout.bin_home.join("skwir")).unwrap();
        install(&layout, &layout.portals);
        remove(&layout, &layout.portals).unwrap();
        assert_eq!(fs::read_link(layout.bin_home.join("skwir")).unwrap(), PathBuf::from("/usr/bin/skwir"));
    }

    #[test]
    fn skwird_stop_is_run_from_the_copy() {
        let tmp = tempfile::tempdir().unwrap();
        let log = tmp.path().join("log");
        let daemon = tmp.path().join("copy/usr/bin/skwird");
        put(&daemon, &format!("#!/bin/sh\necho \"$@\" >> '{}'\n", log.display()));
        fs::set_permissions(&daemon, fs::Permissions::from_mode(0o755)).unwrap();
        stop_daemon(&tmp.path().join("copy"));
        assert_eq!(fs::read_to_string(&log).unwrap(), "stop\n");
        stop_daemon(&tmp.path().join("nothing there"));
    }
}
