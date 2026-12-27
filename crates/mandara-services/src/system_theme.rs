//! The shell's light/dark mode made the desktop's (`theme.sync_system`).
//!
//! | Where | Key | Written |
//! |---|---|---|
//! | `gsettings` (when installed) | `org.gnome.desktop.interface color-scheme` | `prefer-dark` / `prefer-light` |
//! | `gsettings` (when installed) | `org.gnome.desktop.interface gtk-theme` | the theme's own light / dark variant, only when it is installed |
//! | `~/.config/gtk-3.0/settings.ini`, `gtk-4.0/settings.ini` | `[Settings] gtk-application-prefer-dark-theme` | only when the key is already there |
//! | the same files | `[Settings] gtk-theme-name` | the variant, only when the key is there and the variant installed |
//!
//! The XDG Settings portal reads `color-scheme` and tells every app that
//! listens (GTK 4 / libadwaita, Qt 6, browsers, Electron), so they switch
//! live. GTK 3 has no such preference: its themes come in light and dark
//! variants, so the variant of the theme already chosen is swapped in.
//! Nothing else in those files changes, a key that isn't there isn't
//! added, and a theme without an installed variant is left alone.

use std::path::{Path, PathBuf};
use std::process::{Command, Output, Stdio};
use std::time::{Duration, Instant};

use crate::icons::apply::ini_get;

const SCHEMA: &str = "org.gnome.desktop.interface";
const SCHEME_KEY: &str = "color-scheme";
const GTK_THEME_KEY: &str = "gtk-theme";
const SECTION: &str = "Settings";
const PREFER_DARK_KEY: &str = "gtk-application-prefer-dark-theme";
const THEME_NAME_KEY: &str = "gtk-theme-name";
/// Each GTK's settings file, and the folder its themes keep their CSS in.
const SETTINGS_FILES: [(&str, Gtk); 2] = [("gtk-3.0/settings.ini", Gtk::Three), ("gtk-4.0/settings.ini", Gtk::Four)];

/// A GTK major version: each loads only its own themes.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Gtk {
    Three,
    Four,
}
/// GTK 3 draws Adwaita and its dark variant without any files.
const BUILTIN_THEMES: [&str; 3] = ["Adwaita", "Adwaita-dark", "HighContrast"];
/// The themes GTK 4 draws without any files (`Default` from 4.14 on).
const BUILTIN_GTK4_THEMES: [&str; 8] =
    ["Adwaita", "Adwaita-dark", "HighContrast", "HighContrastInverse", "Default", "Default-dark", "Default-hc", "Default-hc-dark"];
/// A theme name is a folder name; longer ones can't be installed.
const MAX_THEME_NAME: usize = 255;
/// More words than any real theme name has.
const MAX_THEME_WORDS: usize = 16;
/// A `gsettings` call still running after this is stopped.
const GSETTINGS_TIMEOUT: Duration = Duration::from_secs(5);
/// How often a running `gsettings` call is checked.
const GSETTINGS_POLL: Duration = Duration::from_millis(10);

/// The `gsettings` tool for [`SCHEMA`], replaceable in tests.
pub trait Gsettings {
    /// The current value, `Ok(None)` when the schema or key isn't
    /// installed, `Err` when asking failed.
    fn get(&self, key: &str) -> Result<Option<String>, String>;
    /// `Err`'s flag: the write may have landed all the same (it was
    /// stopped at its deadline after it started).
    fn set(&self, key: &str, value: &str) -> Result<(), (String, bool)>;
}

/// The real `gsettings` command (absent: nothing to do).
pub struct GsettingsCommand;

impl Gsettings for GsettingsCommand {
    fn get(&self, key: &str) -> Result<Option<String>, String> {
        match run(crate::gsettings::program(), &["get", SCHEMA, key], true, GSETTINGS_TIMEOUT) {
            // Not installed, or no such schema or key.
            Run::Missing => Ok(None),
            Run::Done(out) if out.status.success() => Ok(Some(unquote(String::from_utf8_lossy(&out.stdout).trim()))),
            Run::Done(_) => {
                crate::gsettings::unusable(&format!("gsettings has no {SCHEMA} {key} (are the GNOME desktop schemas installed?)"));
                Ok(None)
            }
            Run::TimedOut => Err(format!("gsettings get {SCHEMA} {key} timed out")),
            Run::Unreadable => Err(format!("gsettings get {SCHEMA} {key}: unreadable output")),
        }
    }

    fn set(&self, key: &str, value: &str) -> Result<(), (String, bool)> {
        // Its output isn't read: the exit status decides, and the read-back
        // in `set_confirmed` whether the value was saved.
        match run(crate::gsettings::program(), &["set", SCHEMA, key, value], false, GSETTINGS_TIMEOUT) {
            Run::Done(out) if out.status.success() => Ok(()),
            // dconf may have taken it before the command was stopped.
            Run::TimedOut => Err((format!("gsettings set {SCHEMA} {key} {value} timed out"), true)),
            Run::Missing | Run::Unreadable | Run::Done(_) => Err((format!("gsettings set {SCHEMA} {key} {value} failed"), false)),
        }
    }
}

/// How a command with a deadline ended.
enum Run {
    /// It couldn't be started.
    Missing,
    Done(Output),
    /// Stopped at the deadline (killed and reaped).
    TimedOut,
    /// It ran, but its output couldn't be read.
    Unreadable,
}

/// Runs `program` with `args` for at most `timeout`, its output included
/// when `capture` (a process it started may hold the output open after it
/// exits); without, the exit status alone ends it.
fn run(program: impl AsRef<std::ffi::OsStr>, args: &[&str], capture: bool, timeout: Duration) -> Run {
    let stdout = if capture { Stdio::piped() } else { Stdio::null() };
    let child = Command::new(program).args(args).stdin(Stdio::null()).stdout(stdout).stderr(Stdio::null()).spawn();
    let Ok(mut child) = child else { return Run::Missing };
    let deadline = Instant::now() + timeout;
    // A short-lived reader: it ends when the output closes, and is left
    // behind (never joined) if that outlasts the deadline.
    let (sent, output) = std::sync::mpsc::sync_channel(1);
    if let Some(mut stdout) = child.stdout.take() {
        std::thread::spawn(move || {
            let mut bytes = Vec::new();
            let _ = sent.send(std::io::Read::read_to_end(&mut stdout, &mut bytes).map(|_| bytes));
        });
    }
    let status = loop {
        match child.try_wait() {
            Ok(Some(status)) => break Some(status),
            Ok(None) if Instant::now() < deadline => std::thread::sleep(GSETTINGS_POLL),
            Ok(None) | Err(_) => break None,
        }
    };
    let stdout = match status {
        Some(_) if !capture => Some(Ok(Vec::new())),
        Some(_) => output.recv_timeout(deadline.saturating_duration_since(Instant::now())).ok(),
        None => None,
    };
    match (status, stdout) {
        (Some(status), Some(Ok(stdout))) => Run::Done(Output { status, stdout, stderr: Vec::new() }),
        (Some(_), Some(Err(_))) => Run::Unreadable,
        _ => {
            // Already gone is fine: wait reaps it either way.
            let _ = child.kill();
            let _ = child.wait();
            Run::TimedOut
        }
    }
}

/// Sets `key` and reads it back: `gsettings set` succeeds once dconf
/// takes the write, before it is saved, so only a fresh read shows that
/// it was.
/// The error says whether `gsettings set` itself succeeded: the value may
/// then have landed (and be reported back by the portal) all the same.
/// `Ok`/`Err` carry when the set returned (`None`: it wasn't sent): a
/// reading taken during the confirming read may already hold the value.
/// A set stopped at its deadline may have landed: it counts as sent, from
/// when it was stopped (its echo is expected all the while it ran, and a
/// reading taken before then may predate the write).
fn set_confirmed(gs: &dyn Gsettings, key: &str, value: &str) -> Result<Instant, (String, Option<Instant>)> {
    gs.set(key, value).map_err(|(error, maybe)| (error, maybe.then(Instant::now)))?;
    let sent = Instant::now();
    match gs.get(key) {
        Ok(Some(saved)) if saved == value => Ok(sent),
        Ok(_) => Err((format!("gsettings {SCHEMA} {key} {value} was not saved"), Some(sent))),
        Err(error) => Err((format!("gsettings {SCHEMA} {key} {value} unconfirmed: {error}"), Some(sent))),
    }
}

/// `'prefer-dark'` → `prefer-dark`.
fn unquote(s: &str) -> String {
    s.strip_prefix('\'').and_then(|s| s.strip_suffix('\'')).unwrap_or(s).to_string()
}

/// Where apply reads and writes (a temporary folder in tests).
#[derive(Clone, Debug)]
pub struct Env {
    /// `~/.config`.
    pub config: PathBuf,
    /// Folders holding GTK themes, searched for a theme's variant.
    pub theme_dirs: Vec<PathBuf>,
    /// The installed GTK 3 and GTK 4 minor versions (`None`: not found),
    /// which decide the versioned theme folders each searches.
    pub gtk_minor: [Option<u32>; 2],
}

/// GTK 3's last minor version: there will be no 3.26.
const GTK3_LAST_MINOR: u32 = 24;

/// The newest GTK 4 minor version known when this was written: taken
/// when the library can't be found, so a newer one's folders aren't
/// searched but a current runtime's are.
const GTK4_KNOWN_MINOR: u32 = 24;

/// The GTK 3 and GTK 4 minor versions installed in `dirs`, or the latest
/// known ones when a library isn't there (a non-standard prefix).
fn gtk_minors(dirs: &[PathBuf]) -> [Option<u32>; 2] {
    [
        Some(installed_gtk_minor(dirs, 3).unwrap_or(GTK3_LAST_MINOR)),
        Some(installed_gtk_minor(dirs, 4).unwrap_or(GTK4_KNOWN_MINOR)),
    ]
}

/// Library folders searched for the installed GTK.
const LIB_DIRS: [&str; 5] = ["/usr/lib", "/usr/lib64", "/usr/lib/x86_64-linux-gnu", "/usr/lib/aarch64-linux-gnu", "/usr/local/lib"];

/// The minor version of the installed GTK `major`, from its library's file
/// name (`libgtk-3.so.0.2420.32` is 3.24, `libgtk-4.so.1.1800.2` is 4.18).
fn installed_gtk_minor(dirs: &[PathBuf], major: u32) -> Option<u32> {
    let prefix = match major {
        3 => "libgtk-3.so.0.",
        _ => "libgtk-4.so.1.",
    };
    dirs.iter()
        .flat_map(|dir| std::fs::read_dir(dir).into_iter().flatten().flatten())
        .filter_map(|entry| {
            let name = entry.file_name();
            let version = name.to_str()?.strip_prefix(prefix)?.split('.').next()?.parse::<u32>().ok()?;
            Some(version / 100)
        })
        .max()
}

/// The versioned folders GTK searches for a theme's `gtk.css`, as its
/// `_gtk_css_find_theme_dir` does: from its own minor (an odd, development
/// one rounded up) down by two to `.0`. Unknown, only `.0`.
fn searched_minors(minor: Option<u32>) -> impl Iterator<Item = u32> {
    let top = minor.map_or(0, |m| m + m % 2);
    (0..=top).rev().step_by(2)
}

impl Env {
    pub fn current() -> Self {
        let home = dirs::home_dir().unwrap_or_default();
        let mut theme_dirs = vec![home.join(".themes")];
        theme_dirs.push(dirs::data_dir().unwrap_or_else(|| home.join(".local/share")).join("themes"));
        let data_dirs = std::env::var_os("XDG_DATA_DIRS").filter(|v| !v.is_empty());
        let data_dirs = data_dirs.as_deref().unwrap_or_else(|| std::ffi::OsStr::new("/usr/local/share:/usr/share"));
        theme_dirs.extend(std::env::split_paths(data_dirs).filter(|p| p.is_absolute()).map(|p| p.join("themes")));
        // Nix keeps the desktop's libraries in its profiles. Not
        // LD_LIBRARY_PATH: it is this process's, and may bundle another GTK.
        let mut libs: Vec<PathBuf> = LIB_DIRS.iter().map(PathBuf::from).collect();
        libs.push(PathBuf::from("/run/current-system/sw/lib"));
        libs.push(home.join(".nix-profile/lib"));
        let gtk_minor = gtk_minors(&libs);
        Self { config: dirs::config_dir().unwrap_or_else(|| home.join(".config")), theme_dirs, gtk_minor }
    }

    /// A GTK 3 theme by this name can be loaded.
    fn has_gtk3_theme(&self, name: &str) -> bool {
        self.has_theme(name, Gtk::Three)
    }

    /// A theme by this name can be loaded by that GTK.
    fn has_theme(&self, name: &str, gtk: Gtk) -> bool {
        let (builtin, major, minor): (&[&str], _, _) = match gtk {
            Gtk::Three => (&BUILTIN_THEMES, 3, self.gtk_minor[0]),
            Gtk::Four => (&BUILTIN_GTK4_THEMES, 4, self.gtk_minor[1]),
        };
        // GTK loads `gtk.css` from the first versioned folder it searches
        // that has one: a folder without one is no theme.
        let styled = |theme: PathBuf| searched_minors(minor).any(|m| theme.join(format!("gtk-{major}.{m}")).join("gtk.css").is_file());
        builtin.contains(&name) || self.theme_dirs.iter().any(|dir| styled(dir.join(name)))
    }
}

/// What apply changed (`gsettings:<key>` or a settings file).
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Report {
    pub changed: Vec<String>,
    /// The desktop's color-scheme now holds the mode (it was set, or
    /// already was). `false` without gsettings or when setting it failed.
    pub scheme: bool,
    /// Setting the color-scheme succeeded but reading it back didn't show
    /// it: it may have changed all the same, so its echo may still come.
    pub scheme_unconfirmed: bool,
    /// When the color-scheme write returned, if it was sent: the GTK
    /// targets after it may take much longer.
    pub scheme_at: Option<Instant>,
    /// The first target that failed, after every other one had its turn.
    pub error: Option<String>,
}

/// The `color-scheme` value for a mode.
pub fn scheme_value(dark: bool) -> &'static str {
    if dark { "prefer-dark" } else { "prefer-light" }
}

/// Splits a theme name into its `-` separated words.
fn words(name: &str) -> Vec<&str> {
    name.split('-').collect()
}

/// `light` → `dark` in the word's own case (`Light` → `Dark`, `LIGHT` → `DARK`).
fn same_case(model: &str, word: &str) -> String {
    if model.chars().all(|c| !c.is_lowercase()) {
        word.to_uppercase()
    } else if model.starts_with(char::is_uppercase) {
        let mut out = word[..1].to_uppercase();
        out.push_str(&word[1..]);
        out
    } else {
        word.to_string()
    }
}

/// The variant of GTK theme `name` for `dark`, when it differs from `name`
/// and `installed` has it. `Orchis-Dark-Compact` ↔ `Orchis-Compact`,
/// `adw-gtk3` ↔ `adw-gtk3-dark`, `Layan-Light` ↔ `Layan-Dark`.
pub fn gtk_variant(name: &str, dark: bool, installed: impl Fn(&str) -> bool) -> Option<String> {
    if name.is_empty() || name.len() > MAX_THEME_NAME || name.contains('/') {
        return None;
    }
    let parts = words(name);
    if parts.len() > MAX_THEME_WORDS {
        return None;
    }
    let position = |word: &str| parts.iter().position(|w| w.eq_ignore_ascii_case(word));
    // `parts` with the word at `at` replaced (`Some`) or removed (`None`).
    let with = |at: usize, word: Option<&str>| {
        let mut out: Vec<&str> = parts.clone();
        match word {
            Some(word) => out[at] = word,
            None => {
                out.remove(at);
            }
        }
        out.join("-")
    };
    let mut candidates: Vec<String> = Vec::new();
    if dark {
        if position("dark").is_some() {
            return None;
        }
        match position("light") {
            // `Layan-Light` → `Layan-Dark`.
            Some(at) => {
                let word = same_case(parts[at], "dark");
                candidates.extend([with(at, Some(&word)), with(at, Some("dark")), with(at, Some("Dark"))]);
            }
            // `Foo` → `Foo-dark` / `Foo-Dark`, then inside: `Foo-Compact` → `Foo-Dark-Compact`.
            None => {
                for at in (1..=parts.len()).rev() {
                    for word in ["dark", "Dark"] {
                        let mut inserted = parts.clone();
                        inserted.insert(at, word);
                        candidates.push(inserted.join("-"));
                    }
                }
            }
        }
    } else {
        // `Orchis-Dark-Compact` → `Orchis-Compact`, else `…-Light-…`.
        let at = position("dark")?;
        if parts.len() > 1 {
            candidates.push(with(at, None));
        }
        let word = same_case(parts[at], "light");
        candidates.extend([with(at, Some(&word)), with(at, Some("light")), with(at, Some("Light"))]);
    }
    candidates.into_iter().find(|c| c != name && installed(c))
}

/// Makes `dark` the desktop's mode. Every target is tried; the first error
/// is kept in the report. Without `color_scheme` only the GTK targets
/// change (the desktop already prefers `dark`; writing it back could undo
/// a newer change made there).
pub fn apply(dark: bool, color_scheme: bool, env: &Env, gs: &dyn Gsettings) -> Report {
    let mut report = Report::default();
    let mut errors: Vec<String> = Vec::new();
    let scheme = scheme_value(dark);
    // Each target fails on its own: the others still get their turn.
    if color_scheme {
        match gs.get(SCHEME_KEY) {
            Ok(Some(current)) if current == scheme => report.scheme = true,
            Ok(Some(_)) => match set_confirmed(gs, SCHEME_KEY, scheme) {
                Ok(sent) => {
                    report.scheme_at = Some(sent);
                    report.scheme = true;
                    report.changed.push(format!("gsettings:{SCHEME_KEY}"));
                }
                Err((error, sent)) => {
                    report.scheme_unconfirmed = sent.is_some();
                    report.scheme_at = sent;
                    errors.push(error);
                }
            },
            Ok(None) => {}
            Err(error) => errors.push(error),
        }
    }
    match gs.get(GTK_THEME_KEY) {
        Ok(Some(current)) => {
            if let Some(variant) = gtk_variant(&current, dark, |n| env.has_gtk3_theme(n)) {
                match set_confirmed(gs, GTK_THEME_KEY, &variant) {
                    Ok(_) => report.changed.push(format!("gsettings:{GTK_THEME_KEY}")),
                    Err((error, _)) => errors.push(error),
                }
            }
        }
        Ok(None) => {}
        Err(error) => errors.push(error),
    }
    for (file, gtk) in SETTINGS_FILES {
        match apply_settings_ini(&env.config.join(file), dark, env, gtk) {
            Ok(true) => report.changed.push(file.to_string()),
            Ok(false) => {}
            Err(FileError::Landed(error)) => {
                report.changed.push(file.to_string());
                errors.push(error);
            }
            Err(FileError::Failed(error)) => errors.push(error),
        }
    }
    report.error = errors.into_iter().next();
    report
}

/// `text` with the value of every `[section] key` line replaced by `value`.
/// Every other byte stays, line endings and a missing final newline
/// included.
fn replace_value(text: &str, section: &str, key: &str, value: &str) -> String {
    let mut out = String::with_capacity(text.len() + value.len());
    let mut active = false;
    for line in text.split_inclusive('\n') {
        let body = line.trim_end_matches(['\r', '\n']);
        let ending = &line[body.len()..];
        let trimmed = body.trim();
        if let Some(name) = trimmed.strip_prefix('[').and_then(|s| s.strip_suffix(']')) {
            active = name == section;
        } else if active
            && !trimmed.starts_with(['#', ';'])
            && let Some((k, old)) = body.split_once('=')
            && k.trim() == key
        {
            out.push_str(k);
            out.push('=');
            let lead = old.len() - old.trim_start().len();
            let tail = lead + old.trim().len();
            out.push_str(&old[..lead]);
            out.push_str(value);
            out.push_str(&old[tail..]);
            out.push_str(ending);
            continue;
        }
        out.push_str(line);
    }
    out
}

/// `true`/`false` in the style the file already uses (`1`/`0` stays numeric).
fn prefer_dark_value(current: &str, dark: bool) -> &'static str {
    match (current.trim().parse::<i64>().is_ok(), dark) {
        (true, true) => "1",
        (true, false) => "0",
        (false, true) => "true",
        (false, false) => "false",
    }
}

/// The settings file's text for `dark`, `None` when nothing changes.
fn settings_ini_text(text: &str, dark: bool, installed: impl Fn(&str) -> bool) -> Option<String> {
    let mut next = text.to_string();
    if let Some(current) = ini_get(text, SECTION, PREFER_DARK_KEY) {
        let value = prefer_dark_value(&current, dark);
        if current != value {
            next = replace_value(&next, SECTION, PREFER_DARK_KEY, value);
        }
    }
    if let Some(theme) = ini_get(text, SECTION, THEME_NAME_KEY)
        && let Some(variant) = gtk_variant(&theme, dark, &installed)
    {
        next = replace_value(&next, SECTION, THEME_NAME_KEY, &variant);
    }
    (next != text).then_some(next)
}

fn apply_settings_ini(path: &Path, dark: bool, env: &Env, gtk: Gtk) -> Result<bool, FileError> {
    use FileError::{Failed, Landed};
    let text = match std::fs::read_to_string(path) {
        Ok(text) => text,
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Ok(false),
        Err(error) => return Err(Failed(format!("{}: {error}", path.display()))),
    };
    let Some(next) = settings_ini_text(&text, dark, |n| env.has_theme(n, gtk)) else { return Ok(false) };
    // Read-compare-write under the file's lock: an edit made meanwhile by
    // another app is never overwritten.
    let written = (|| -> anyhow::Result<()> {
        let lock = mandara_theme::templates::WriteLock::new(path)?;
        let before = lock.check(text.as_bytes())?;
        mandara_config::store::write_atomic_checked(&lock, before, next.as_bytes()).map(|_| ())
    })();
    match written {
        Ok(()) => Ok(true),
        // The new text is in place (only saving the folder failed, say):
        // the change happened, and the error is still reported.
        Err(error) if std::fs::read_to_string(path).is_ok_and(|now| now == next) => Err(Landed(format!("{}: {error:#}", path.display()))),
        Err(error) => Err(Failed(format!("{}: {error:#}", path.display()))),
    }
}

/// Why a settings file wasn't cleanly written.
enum FileError {
    /// The file wasn't changed.
    Failed(String),
    /// The file holds the new text, but finishing the write failed.
    Landed(String),
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::cell::{Cell, RefCell};
    use std::collections::HashMap;

    #[derive(Default)]
    struct FakeGsettings {
        values: RefCell<HashMap<String, String>>,
        refuse: bool,
        /// The color-scheme key never answers.
        scheme_hangs: bool,
        /// `set` succeeds but the value is never saved (a failed dconf commit).
        loses_writes: bool,
        /// `set` is stopped at its deadline after dconf took the value.
        set_times_out: bool,
        /// When the last color-scheme read started.
        scheme_read: Cell<Option<Instant>>,
    }

    impl FakeGsettings {
        fn value(&self, key: &str) -> Option<String> {
            self.values.borrow().get(key).cloned()
        }

        fn with(pairs: &[(&str, &str)]) -> Self {
            Self { values: RefCell::new(pairs.iter().map(|(k, v)| (k.to_string(), v.to_string())).collect()), refuse: false, scheme_hangs: false, loses_writes: false, set_times_out: false, scheme_read: Cell::new(None) }
        }
    }

    impl Gsettings for FakeGsettings {
        fn get(&self, key: &str) -> Result<Option<String>, String> {
            if key == SCHEME_KEY {
                self.scheme_read.set(Some(Instant::now()));
                // A read that takes a moment, like the real one.
                std::thread::sleep(std::time::Duration::from_millis(2));
            }
            if self.scheme_hangs && key == SCHEME_KEY {
                return Err("timed out".into());
            }
            Ok(self.value(key))
        }

        fn set(&self, key: &str, value: &str) -> Result<(), (String, bool)> {
            if self.refuse {
                return Err((format!("gsettings set {SCHEMA} {key} {value} failed"), false));
            }
            if !self.loses_writes {
                self.values.borrow_mut().insert(key.into(), value.into());
            }
            if self.set_times_out {
                return Err((format!("gsettings set {SCHEMA} {key} {value} timed out"), true));
            }
            Ok(())
        }
    }

    fn env(root: &Path, themes: &[&str]) -> Env {
        let dir = root.join("themes");
        for theme in themes {
            let gtk3 = dir.join(theme).join("gtk-3.0");
            std::fs::create_dir_all(&gtk3).unwrap();
            std::fs::write(gtk3.join("gtk.css"), "").unwrap();
        }
        Env { config: root.join("config"), theme_dirs: vec![dir], gtk_minor: [Some(24), Some(16)] }
    }

    #[test]
    fn variants_follow_the_theme_family() {
        let have = |names: &'static [&'static str]| move |n: &str| names.contains(&n);
        assert_eq!(gtk_variant("adw-gtk3-dark", false, have(&["adw-gtk3"])).as_deref(), Some("adw-gtk3"));
        assert_eq!(gtk_variant("adw-gtk3", true, have(&["adw-gtk3-dark"])).as_deref(), Some("adw-gtk3-dark"));
        assert_eq!(gtk_variant("Orchis-Dark-Compact", false, have(&["Orchis-Compact"])).as_deref(), Some("Orchis-Compact"));
        assert_eq!(gtk_variant("Orchis-Compact", true, have(&["Orchis-Dark-Compact"])).as_deref(), Some("Orchis-Dark-Compact"));
        assert_eq!(gtk_variant("Layan-Light", true, have(&["Layan-Dark"])).as_deref(), Some("Layan-Dark"));
        assert_eq!(gtk_variant("Breeze-Dark", false, have(&["Breeze"])).as_deref(), Some("Breeze"));
        assert_eq!(gtk_variant("Nordic-DARK", false, have(&["Nordic-LIGHT"])).as_deref(), Some("Nordic-LIGHT"));
        assert_eq!(gtk_variant("Adwaita", true, have(&["Adwaita-dark"])).as_deref(), Some("Adwaita-dark"));
    }

    #[test]
    fn a_missing_variant_or_the_right_one_changes_nothing() {
        let none = |_: &str| false;
        let all = |_: &str| true;
        assert_eq!(gtk_variant("Orchis-Red-Dark", false, none), None, "no light variant installed");
        assert_eq!(gtk_variant("adw-gtk3-dark", true, all), None, "already dark");
        assert_eq!(gtk_variant("adw-gtk3", false, all), None, "already light");
        assert_eq!(gtk_variant("Layan-Light", false, all), None, "already light");
    }

    #[test]
    fn apply_sets_the_portal_preference_and_the_gtk3_variant() {
        let dir = tempfile::tempdir().unwrap();
        let env = env(dir.path(), &["adw-gtk3", "adw-gtk3-dark"]);
        let gs = FakeGsettings::with(&[(SCHEME_KEY, "prefer-dark"), (GTK_THEME_KEY, "adw-gtk3-dark")]);
        let report = apply(false, true, &env, &gs);
        assert_eq!(gs.value(SCHEME_KEY).as_deref(), Some("prefer-light"));
        assert_eq!(gs.value(GTK_THEME_KEY).as_deref(), Some("adw-gtk3"));
        assert_eq!(report.changed, ["gsettings:color-scheme", "gsettings:gtk-theme"]);
        assert!(report.scheme && report.error.is_none());
        let confirming = gs.scheme_read.get().unwrap();
        assert!(report.scheme_at.is_some_and(|at| at <= confirming), "stamped when the set returned, before the confirming read");
        assert_eq!(apply(false, true, &env, &gs), Report { scheme: true, ..Report::default() }, "nothing left to change");
        apply(true, true, &env, &gs);
        assert_eq!(gs.value(SCHEME_KEY).as_deref(), Some("prefer-dark"));
        assert_eq!(gs.value(GTK_THEME_KEY).as_deref(), Some("adw-gtk3-dark"));
    }

    #[test]
    fn a_gtk_only_refresh_never_writes_the_color_scheme() {
        let dir = tempfile::tempdir().unwrap();
        let env = env(dir.path(), &["adw-gtk3", "adw-gtk3-dark"]);
        let gs = FakeGsettings::with(&[(SCHEME_KEY, "prefer-light"), (GTK_THEME_KEY, "adw-gtk3")]);
        let report = apply(true, false, &env, &gs);
        assert_eq!(gs.value(SCHEME_KEY).as_deref(), Some("prefer-light"));
        assert_eq!(gs.value(GTK_THEME_KEY).as_deref(), Some("adw-gtk3-dark"));
        assert_eq!(report.changed, ["gsettings:gtk-theme"]);
    }

    #[test]
    fn without_gsettings_only_the_files_change() {
        let dir = tempfile::tempdir().unwrap();
        let env = env(dir.path(), &[]);
        let gs = FakeGsettings::default();
        assert_eq!(apply(true, true, &env, &gs), Report::default(), "no scheme to hold the mode");
        assert!(!env.config.exists(), "no settings file is created");
    }

    #[test]
    fn settings_files_keep_every_other_line_and_never_gain_keys() {
        let dir = tempfile::tempdir().unwrap();
        let env = env(dir.path(), &["Orchis-Red"]);
        let gtk3 = env.config.join("gtk-3.0/settings.ini");
        let gtk4 = env.config.join("gtk-4.0/settings.ini");
        std::fs::create_dir_all(gtk3.parent().unwrap()).unwrap();
        std::fs::create_dir_all(gtk4.parent().unwrap()).unwrap();
        let body3 = "# mine\n[Settings]\ngtk-application-prefer-dark-theme=true\ngtk-font-name=Inter 11\ngtk-theme-name=Orchis-Red-Dark\n";
        std::fs::write(&gtk3, body3).unwrap();
        std::fs::write(&gtk4, "[Settings]\ngtk-cursor-blink=true\n").unwrap();
        let report = apply(false, true, &env, &FakeGsettings::default());
        assert_eq!(report.changed, ["gtk-3.0/settings.ini"]);
        assert_eq!(
            std::fs::read_to_string(&gtk3).unwrap(),
            "# mine\n[Settings]\ngtk-application-prefer-dark-theme=false\ngtk-font-name=Inter 11\ngtk-theme-name=Orchis-Red\n"
        );
        assert_eq!(std::fs::read_to_string(&gtk4).unwrap(), "[Settings]\ngtk-cursor-blink=true\n", "no key added");
    }

    #[test]
    fn crlf_files_and_missing_final_newlines_keep_their_bytes() {
        let text = "; mine\r\n[Settings]\r\ngtk-theme-name = Orchis-Red-Dark\r\ngtk-application-prefer-dark-theme=true  ";
        assert_eq!(
            settings_ini_text(text, false, |n| n == "Orchis-Red").as_deref(),
            Some("; mine\r\n[Settings]\r\ngtk-theme-name = Orchis-Red\r\ngtk-application-prefer-dark-theme=false  ")
        );
    }

    #[test]
    fn a_blank_value_is_filled_without_doubling_its_spaces() {
        assert_eq!(replace_value("[Settings]\nk=   \n", "Settings", "k", "v"), "[Settings]\nk=   v\n");
    }

    #[test]
    fn oversized_theme_names_are_never_searched() {
        let long = "a-".repeat(40_000);
        assert_eq!(gtk_variant(&long, true, |_| true), None);
        assert_eq!(gtk_variant(&"x".repeat(300), true, |_| true), None);
        assert_eq!(gtk_variant("../evil-Dark", false, |_| true), None);
    }

    #[test]
    fn numeric_preference_stays_numeric() {
        let text = "[Settings]\ngtk-application-prefer-dark-theme=1\n";
        assert_eq!(settings_ini_text(text, false, |_| false).as_deref(), Some("[Settings]\ngtk-application-prefer-dark-theme=0\n"));
        assert_eq!(settings_ini_text(text, true, |_| false), None);
    }

    #[test]
    fn a_symlinked_settings_file_keeps_its_link() {
        let dir = tempfile::tempdir().unwrap();
        let env = env(dir.path(), &[]);
        let real = dir.path().join("dotfiles/settings.ini");
        std::fs::create_dir_all(real.parent().unwrap()).unwrap();
        std::fs::write(&real, "[Settings]\ngtk-application-prefer-dark-theme=false\n").unwrap();
        let link = env.config.join("gtk-4.0/settings.ini");
        std::fs::create_dir_all(link.parent().unwrap()).unwrap();
        std::os::unix::fs::symlink(&real, &link).unwrap();
        assert_eq!(apply(true, true, &env, &FakeGsettings::default()).error, None);
        assert!(std::fs::symlink_metadata(&link).unwrap().file_type().is_symlink());
        assert_eq!(std::fs::read_to_string(&real).unwrap(), "[Settings]\ngtk-application-prefer-dark-theme=true\n");
    }

    #[test]
    fn a_hung_color_scheme_leaves_the_gtk_targets_alone() {
        let dir = tempfile::tempdir().unwrap();
        let env = env(dir.path(), &["adw-gtk3", "adw-gtk3-dark"]);
        let gs = FakeGsettings { scheme_hangs: true, ..FakeGsettings::with(&[(SCHEME_KEY, "prefer-light"), (GTK_THEME_KEY, "adw-gtk3")]) };
        let report = apply(true, true, &env, &gs);
        assert_eq!(report.error.as_deref(), Some("timed out"));
        assert!(!report.scheme);
        assert_eq!(report.changed, ["gsettings:gtk-theme"]);
        assert_eq!(gs.value(GTK_THEME_KEY).as_deref(), Some("adw-gtk3-dark"));
    }

    #[test]
    fn an_unsaved_write_is_no_change() {
        let dir = tempfile::tempdir().unwrap();
        let env = env(dir.path(), &[]);
        let gs = FakeGsettings { loses_writes: true, ..FakeGsettings::with(&[(SCHEME_KEY, "prefer-light")]) };
        let report = apply(true, true, &env, &gs);
        assert!(!report.scheme && report.changed.is_empty());
        assert!(report.scheme_unconfirmed, "it may still have landed");
        assert!(report.error.is_some_and(|e| e.contains("not saved")));
        // Refused outright, it never landed.
        let gs = FakeGsettings { refuse: true, ..FakeGsettings::with(&[(SCHEME_KEY, "prefer-light")]) };
        assert!(!apply(true, true, &env, &gs).scheme_unconfirmed);
    }

    #[test]
    fn gtk_4_settings_only_get_a_theme_gtk_4_loads() {
        let dir = tempfile::tempdir().unwrap();
        let env = env(dir.path(), &["Foo", "Foo-Dark"]); // GTK 3 CSS only
        // A GTK 4 folder without a stylesheet isn't a GTK 4 theme.
        std::fs::create_dir_all(dir.path().join("themes/Foo/gtk-4.0")).unwrap();
        for name in ["gtk-3.0", "gtk-4.0"] {
            let path = env.config.join(name).join("settings.ini");
            std::fs::create_dir_all(path.parent().unwrap()).unwrap();
            std::fs::write(&path, "[Settings]\ngtk-theme-name=Foo-Dark\n").unwrap();
        }
        apply(false, true, &env, &FakeGsettings::default());
        let read = |name: &str| std::fs::read_to_string(env.config.join(name).join("settings.ini")).unwrap();
        assert_eq!(read("gtk-3.0"), "[Settings]\ngtk-theme-name=Foo\n");
        assert_eq!(read("gtk-4.0"), "[Settings]\ngtk-theme-name=Foo-Dark\n", "Foo has no GTK 4 CSS");
        assert!(env.has_theme("Default-dark", Gtk::Four) && !env.has_theme("Default-dark", Gtk::Three));
        std::fs::write(dir.path().join("themes/Foo/gtk-4.0/gtk.css"), "").unwrap();
        assert!(env.has_theme("Foo", Gtk::Four), "with its stylesheet it is");
    }

    #[test]
    fn a_set_stopped_at_its_deadline_may_have_landed() {
        let dir = tempfile::tempdir().unwrap();
        let env = env(dir.path(), &[]);
        let gs = FakeGsettings { set_times_out: true, ..FakeGsettings::with(&[(SCHEME_KEY, "prefer-light")]) };
        let report = apply(true, true, &env, &gs);
        assert!(report.scheme_unconfirmed, "its echo may still come");
        assert!(report.scheme_at.is_some(), "stamped when it was stopped");
        assert!(report.error.is_some());
    }

    #[test]
    fn a_versioned_stylesheet_folder_is_a_theme() {
        let dir = tempfile::tempdir().unwrap();
        let env = env(dir.path(), &[]);
        let gtk3 = dir.path().join("themes/Baz/gtk-3.24");
        std::fs::create_dir_all(&gtk3).unwrap();
        std::fs::write(gtk3.join("gtk.css"), "").unwrap();
        let gtk4 = dir.path().join("themes/Baz/gtk-4.16");
        std::fs::create_dir_all(&gtk4).unwrap();
        assert!(env.has_gtk3_theme("Baz"));
        assert!(!env.has_theme("Baz", Gtk::Four), "no stylesheet in gtk-4.16");
        std::fs::write(gtk4.join("gtk.css"), "").unwrap();
        assert!(env.has_theme("Baz", Gtk::Four));
        std::fs::create_dir_all(dir.path().join("themes/Qux/gtk-3.x")).unwrap();
        std::fs::write(dir.path().join("themes/Qux/gtk-3.x/gtk.css"), "").unwrap();
        assert!(!env.has_gtk3_theme("Qux"), "not a GTK version folder");
        // GTK steps down through even minors only, from its own.
        let css = |path: &str| {
            let folder = dir.path().join("themes").join(path);
            std::fs::create_dir_all(&folder).unwrap();
            std::fs::write(folder.join("gtk.css"), "").unwrap();
        };
        css("Odd/gtk-3.23");
        assert!(!env.has_gtk3_theme("Odd"), "an odd minor is never searched");
        css("Newer/gtk-4.18");
        assert!(!env.has_theme("Newer", Gtk::Four), "newer than the GTK 4.16 running");
        css("Older/gtk-4.12");
        assert!(env.has_theme("Older", Gtk::Four));
        let unknown = Env { gtk_minor: [None, None], ..env.clone() };
        assert!(!unknown.has_theme("Older", Gtk::Four), "GTK not found: only .0");
    }

    #[test]
    fn the_installed_gtk_version_comes_from_its_library() {
        let dir = tempfile::tempdir().unwrap();
        for lib in ["libgtk-3.so.0.2420.32", "libgtk-4.so.1.1800.2", "libgtk-4.so.1", "libgtk-3.so"] {
            std::fs::write(dir.path().join(lib), "").unwrap();
        }
        let dirs = [dir.path().to_path_buf()];
        assert_eq!(installed_gtk_minor(&dirs, 3), Some(24));
        assert_eq!(installed_gtk_minor(&dirs, 4), Some(18));
        assert_eq!(installed_gtk_minor(&[dir.path().join("none")], 4), None);
        assert_eq!(gtk_minors(&dirs), [Some(24), Some(18)]);
        // Not found (a Nix store path, say): the latest known minors.
        assert_eq!(gtk_minors(&[dir.path().join("none")]), [Some(GTK3_LAST_MINOR), Some(GTK4_KNOWN_MINOR)]);
        let themes = tempfile::tempdir().unwrap();
        let css = themes.path().join("Nixy-dark/gtk-4.16");
        std::fs::create_dir_all(&css).unwrap();
        std::fs::write(css.join("gtk.css"), "").unwrap();
        let env = Env { config: themes.path().join("config"), theme_dirs: vec![themes.path().into()], gtk_minor: gtk_minors(&[dir.path().join("none")]) };
        assert!(env.has_theme("Nixy-dark", Gtk::Four), "a gtk-4.16 variant counts without the library");
        assert_eq!(searched_minors(Some(17)).collect::<Vec<_>>(), [18, 16, 14, 12, 10, 8, 6, 4, 2, 0]);
    }

    #[test]
    fn an_empty_theme_folder_is_no_theme() {
        let dir = tempfile::tempdir().unwrap();
        let env = env(dir.path(), &["Bar-dark"]);
        std::fs::create_dir_all(dir.path().join("themes/Bar/gtk-3.0")).unwrap();
        assert!(!env.has_gtk3_theme("Bar"));
        assert!(env.has_gtk3_theme("Bar-dark"));
        assert!(env.has_gtk3_theme("Adwaita"), "built in");
        assert_eq!(gtk_variant("Bar-dark", false, |n| env.has_gtk3_theme(n)), None);
    }

    #[test]
    fn output_held_open_by_a_leftover_process_still_times_out() {
        let start = Instant::now();
        let run = run("sh", &["-c", "sleep 3 & echo started"], true, Duration::from_millis(200));
        assert!(matches!(run, Run::TimedOut));
        assert!(start.elapsed() < Duration::from_secs(2));
        assert!(matches!(super::run("echo", &["prefer-dark"], true, Duration::from_secs(5)), Run::Done(out) if out.stdout == b"prefer-dark\n"));
    }

    #[test]
    fn a_set_is_decided_by_its_exit_status() {
        // A leftover process can't hold a set's output open: it has none.
        let start = Instant::now();
        let run = run("sh", &["-c", "sleep 3 & exit 0"], false, Duration::from_millis(500));
        assert!(matches!(run, Run::Done(out) if out.status.success()));
        assert!(start.elapsed() < Duration::from_secs(2));
        assert!(matches!(super::run("false", &[], false, Duration::from_secs(5)), Run::Done(out) if !out.status.success()));
    }

    #[test]
    fn a_command_past_its_deadline_is_stopped_and_reaped() {
        let start = Instant::now();
        assert!(matches!(run("sleep", &["30"], false, Duration::from_millis(50)), Run::TimedOut));
        assert!(start.elapsed() < Duration::from_secs(5), "it didn't wait for the command");
        assert!(matches!(run("true", &[], true, Duration::from_secs(5)), Run::Done(out) if out.status.success()));
        assert!(matches!(run("/nonexistent/gsettings", &[], true, Duration::from_secs(5)), Run::Missing));
    }

    #[test]
    fn a_refused_set_is_reported_after_the_files() {
        let dir = tempfile::tempdir().unwrap();
        let env = env(dir.path(), &[]);
        let path = env.config.join("gtk-3.0/settings.ini");
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        std::fs::write(&path, "[Settings]\ngtk-application-prefer-dark-theme=false\n").unwrap();
        let gs = FakeGsettings { refuse: true, ..FakeGsettings::with(&[(SCHEME_KEY, "prefer-light")]) };
        let report = apply(true, true, &env, &gs);
        assert!(report.error.is_some() && !report.scheme);
        assert_eq!(std::fs::read_to_string(&path).unwrap(), "[Settings]\ngtk-application-prefer-dark-theme=true\n");
    }

    #[test]
    fn portal_values() {
        assert_eq!(scheme_value(true), "prefer-dark");
        assert_eq!(scheme_value(false), "prefer-light");
        assert_eq!(unquote("'prefer-dark'"), "prefer-dark");
    }
}
