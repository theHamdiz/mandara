//! What an uninstall takes along besides the program: the root-owned
//! copies, the cache and the installer's PATH lines; your settings and data
//! when you say so. What stays is named, with where it is.

use std::path::{Path, PathBuf};

use mandara_i18n::{t, tf};

use super::{ADMIN_DIR, ADMIN_EXE, BOOT_LOOK_EXE, I2C_MODULES_LOAD, Installer, Level, path};
use crate::files;
use crate::host::Cmd;
use crate::packages;

/// Mandara's folder below each of your own.
const OWN: &str = "mandara";
/// In the data folder: the apps Mandara installed, removed only when you
/// said so, the key files your VPN connections still name, and the copies of
/// your own files from before Mandara changed them.
const DATA_KEPT: [&str; 4] = ["apps", "vpn", "retired", "doctor-backups"];
/// The fonts Mandara downloaded, below the data folder.
const FONTS: &str = "fonts/mandara";
/// Files an administrator finds on the system, kept on purpose: the login
/// screen's settings, backups and pictures, Boot look's pictures.
const SYSTEM: [&str; 5] = ["/etc/mandara", "/var/lib/mandara-greeter-backups", "/var/lib/mandara-greeter", "/var/lib/mandara-login", "/var/lib/mandara-boot"];
/// Where the login screen's service is named.
const DISPLAY_MANAGER: &str = "/etc/systemd/system/display-manager.service";
const GREETD: &str = "greetd";

impl Installer<'_> {
    /// The copies of Mandara that run as root go too; the login screen's
    /// own is [`Installer::give_login_back`]'s.
    pub(super) fn remove_root_copies(&mut self) {
        let copies: Vec<&str> = [ADMIN_EXE, BOOT_LOOK_EXE].into_iter().filter(|f| self.facts.sys(f).symlink_metadata().is_ok()).collect();
        if copies.is_empty() {
            return;
        }
        let named = |name: &std::ffi::OsStr| copies.iter().any(|f| Path::new(f).file_name() == Some(name));
        let alone = std::fs::read_dir(self.facts.sys(ADMIN_DIR)).is_ok_and(|all| all.flatten().all(|f| named(&f.file_name())));
        let argv: Vec<&str> = if alone { vec!["rm", "-r", "-f", ADMIN_DIR] } else { ["rm", "-f"].into_iter().chain(copies.iter().copied()).collect() };
        if !self.as_root(Cmd::new(&argv)) {
            self.say(Level::Warn, tf("Could not remove {path}. To remove it yourself: {command}", &[("path", &copies.join(", ")), ("command", &self.root_hint(&argv))]));
        }
    }

    /// greetd and cage came with Mandara Login, unless you had them: greetd
    /// may be running this very session, so you remove them, later.
    pub(super) fn name_login_packages(&mut self) {
        if self.dry() {
            return;
        }
        let still_used = std::fs::read_link(self.facts.sys(DISPLAY_MANAGER)).is_ok_and(|unit| unit.file_stem().is_some_and(|name| name == GREETD));
        let all = packages::for_family(self.facts.family).map(|s| s.greeter).unwrap_or_default();
        let there: Vec<&str> = all.iter().copied().filter(|p| Path::new(p).file_name().and_then(|n| n.to_str()).is_some_and(|n| self.has(n) && !(still_used && n == GREETD))).collect();
        let Some(pm) = self.package_manager().filter(|_| !there.is_empty()) else { return };
        let command = self.root_hint(&pm.remove_by_hand_argv(&there));
        self.say(Level::Info, tf("{packages} came with Mandara Login, unless you had them before. If nothing else needs them, remove them after a restart: {command}", &[("packages", &there.join(", ")), ("command", &command)]));
    }

    /// The cache, and the PATH lines once the folder they name is empty
    /// (other programs of yours there are found through them).
    pub(super) fn remove_cache_and_path(&mut self, cache: bool) {
        let folder = self.paths.cache_dir.join(OWN);
        if cache && folder.symlink_metadata().is_ok() {
            if self.dry() {
                self.say(Level::Detail, tf("Would remove {path}", &[("path", &folder.display())]));
            } else {
                self.removed(&folder, remove(&folder));
            }
        }
        if self.dry() || std::fs::read_dir(&self.paths.bin_dir).is_ok_and(|mut dir| dir.next().is_some()) {
            return;
        }
        if let Err(e) = path::remove(&self.facts.home) {
            self.say(Level::Warn, e.to_string());
        }
    }

    /// Your settings and data, when you say so, and what stays. They aren't
    /// offered when something couldn't be put back (`ask`): what it was
    /// before is noted there.
    pub(super) fn settings_and_data(&mut self, ask: bool) {
        let own = [self.paths.config_dir.join(OWN), self.paths.data_dir.join(OWN), self.paths.state_dir.join(OWN)];
        let [config, data, state] = &own;
        if ask && own.iter().any(|dir| dir.is_dir()) && self.ask(t("Also delete everything of yours in Mandara (settings, notes, looks) and the wallpapers, themes and fonts it downloaded? This can't be undone."), false) && !self.dry() {
            // Their list is in the data folder, so they go first.
            for failed in self.probe.remove_downloads() {
                self.say(Level::Warn, failed);
            }
            let fonts = self.paths.data_dir.join(FONTS);
            if fonts.symlink_metadata().is_ok() {
                self.removed(&fonts, remove(&fonts));
            }
            // Your compositor's config still names the emptied drop-ins,
            // and some don't start without them.
            let generated = self.paths.generated();
            let done = clear(&generated, files::GENERATED_DROPINS);
            self.removed(&generated, done);
            // One folder may be two of these: what either keeps stays.
            let kept: [(&PathBuf, &[&str]); 3] = [(config, &["generated"]), (data, &DATA_KEPT), (state, &[])];
            for (dir, _) in kept {
                let keep: Vec<&str> = kept.iter().filter(|(other, _)| *other == dir).flat_map(|(_, keep)| keep.iter().copied()).collect();
                let done = clear(dir, &keep);
                self.removed(dir, done);
            }
        }
        let system = SYSTEM.into_iter().chain([I2C_MODULES_LOAD]).map(|p| self.facts.sys(p));
        let kept: Vec<String> = own.iter().cloned().chain(system).filter(|p| p.exists()).map(|p| p.display().to_string()).collect();
        if !kept.is_empty() {
            self.say(Level::Info, tf("Kept: {paths}", &[("paths", &kept.join(", "))]));
        }
    }

    fn removed(&mut self, what: &Path, done: std::io::Result<()>) {
        if let Err(e) = done {
            self.say(Level::Warn, format!("{}: {e}", what.display()));
        }
    }
}

/// Removes a file, a link (never what it leads to) or a folder.
fn remove(path: &Path) -> std::io::Result<()> {
    match if path.symlink_metadata()?.is_dir() { std::fs::remove_dir_all(path) } else { std::fs::remove_file(path) } {
        Err(e) if e.kind() != std::io::ErrorKind::NotFound => Err(e),
        _ => Ok(()),
    }
}

/// Empties `dir` of all but `keep`, then removes it when nothing is left.
/// A link to a folder elsewhere (your own dotfiles) stays as it is.
fn clear(dir: &Path, keep: &[&str]) -> std::io::Result<()> {
    if !dir.symlink_metadata().is_ok_and(|m| m.is_dir()) {
        return Ok(());
    }
    let gone: Vec<PathBuf> = std::fs::read_dir(dir)?.flatten().filter(|e| !keep.iter().any(|k| e.file_name() == *k)).map(|e| e.path()).collect();
    for path in gone {
        remove(&path)?;
    }
    if std::fs::read_dir(dir)?.next().is_none() { std::fs::remove_dir(dir) } else { Ok(()) }
}
