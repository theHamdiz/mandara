//! Applications & system integration: preferred apps, default apps
//! (`mimeapps.list`) and XDG autostart entries.
//!
//! All three edit the user's own files *non-destructively*:
//!
//! * `~/.config/mimeapps.list` — only the keys Mandara sets in
//!   `[Default Applications]` are rewritten; comments, other keys, other
//!   groups (`[Added Associations]`…) and their order are kept verbatim.
//! * `~/.config/autostart/*.desktop` — enabling / disabling an entry only
//!   toggles its `Hidden=` key (XDG Autostart spec). A system entry from
//!   `/etc/xdg/autostart` is disabled by a user override with
//!   `Hidden=true`, never by touching the system file. Mandara only deletes
//!   entries it created itself (`X-Mandara-Created=true`).

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};

use anyhow::{Context as _, Result, bail};
use mandara_i18n::tk;
use serde::{Deserialize, Serialize};

/// `[apps]`: apps Mandara itself launches (terminal for updates and
/// "open in terminal", file manager for drives / downloads, browser for
/// links). Empty = detect.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct AppsConfig {
    /// Desktop id or command (`com.mitchellh.ghostty`, `kitty`).
    pub terminal: String,
    pub file_manager: String,
    pub browser: String,
    /// Window app ids → desktop entries, for apps whose windows don't name
    /// their `.desktop` file (icons and names in the bar, dock, switcher).
    pub id_map: Vec<AppIdAlias>,
    /// Mandara starts the enabled XDG autostart entries once per login,
    /// unless systemd's `xdg-desktop-autostart.target` already does. Off
    /// by default: compositor configs often start the same apps
    /// (`exec-once`), which would then run twice.
    pub run_autostart: bool,
    /// skwir, Mandara's Files app: on a home-folder install, Mandara
    /// installs it from skwir's latest release and keeps it up to date with
    /// the other update checks. Off: no checks and no updates (an installed
    /// copy stays until you remove it). A packaged Mandara or a skwir your
    /// system installed is always left to the package manager.
    pub skwir: bool,
    /// Playhead, Mandara's Music app: installed and kept up to date the
    /// same way, from Playhead's latest release that carries checksums.
    pub playhead: bool,
    /// con, a terminal you can add: Mandara never installs it by itself,
    /// and keeps the copy you had it install up to date. Off: no checks and
    /// no updates.
    pub con: bool,
}

impl Default for AppsConfig {
    fn default() -> Self {
        Self { terminal: String::new(), file_manager: String::new(), browser: String::new(), id_map: Vec::new(), run_autostart: false, skwir: true, playhead: true, con: true }
    }
}

/// `pattern` (an app id; `*` matches any run of characters) → `desktop`
/// (a desktop id, with or without `.desktop`).
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct AppIdAlias {
    pub pattern: String,
    pub desktop: String,
}

/// Case-insensitive glob match with `*` wildcards.
pub fn glob_match(pattern: &str, text: &str) -> bool {
    let (p, t) = (pattern.to_lowercase(), text.to_lowercase());
    let parts: Vec<&str> = p.split('*').collect();
    if parts.len() == 1 {
        return p == t;
    }
    let mut rest = t.as_str();
    for (i, part) in parts.iter().enumerate() {
        if part.is_empty() {
            continue;
        }
        match rest.find(part) {
            Some(at) if i > 0 || at == 0 => rest = &rest[at + part.len()..],
            _ => return false,
        }
    }
    parts.last().is_some_and(|last| last.is_empty() || t.ends_with(last))
}

/// The desktop id stem an app id maps to (`None` = no alias).
pub fn alias_for<'a>(aliases: &'a [AppIdAlias], app_id: &str) -> Option<&'a str> {
    aliases.iter().find(|a| !a.pattern.trim().is_empty() && glob_match(a.pattern.trim(), app_id)).map(|a| a.desktop.trim().trim_end_matches(".desktop")).filter(|d| !d.is_empty())
}

/// Terminals tried in order when none is configured.
pub const TERMINAL_CANDIDATES: &[&str] = &["ghostty", "kitty", "foot", "alacritty", "wezterm", "konsole", "gnome-terminal", "xfce4-terminal", "xterm"];
/// con's desktop entry: its program isn't on `PATH` when Mandara set it up.
const CON_ENTRY: &str = "co.nowledge.con.desktop";
/// File managers tried in order when none is configured.
pub const FILE_MANAGER_CANDIDATES: &[&str] = &["nautilus", "dolphin", "thunar", "nemo", "pcmanfm-qt", "pcmanfm", "yazi"];

fn on_path(bin: &str) -> bool {
    find_program(bin).is_some()
}

/// The absolute path of a program on `PATH`.
pub(crate) fn find_program(bin: &str) -> Option<PathBuf> {
    std::env::split_paths(&std::env::var_os("PATH")?).map(|folder| folder.join(bin)).find(|file| file.is_absolute() && file.is_file())
}

impl AppsConfig {
    /// The terminal command: configured (desktop id → its `Exec` binary),
    /// else the first installed candidate, else `$TERMINAL`, else con.
    /// [`command_words`] splits it.
    pub fn terminal_command(&self) -> Option<String> {
        resolve_command(&self.terminal).or_else(|| TERMINAL_CANDIDATES.iter().find(|c| on_path(c)).map(|c| c.to_string())).or_else(named_terminal).or_else(con_command)
    }

    /// The terminal that runs apps made for one, when its settings name
    /// it: the preferred one, else con where it is the only terminal.
    /// `None`: `$TERMINAL`, then the installed ones, are tried at launch.
    pub(crate) fn launching_terminal(&self) -> Option<String> {
        resolve_command(&self.terminal).or_else(|| if named_terminal().is_some() || TERMINAL_CANDIDATES.iter().any(|c| on_path(c)) { None } else { con_command() })
    }

    /// The file manager command: configured, else the `inode/directory`
    /// default, else the first installed candidate.
    pub fn file_manager_command(&self) -> Option<String> {
        resolve_command(&self.file_manager)
            .or_else(|| defaults_for(&[crate::open::DIRECTORY]).pop().flatten().and_then(|id| resolve_command(&id)))
            .or_else(|| FILE_MANAGER_CANDIDATES.iter().find(|c| on_path(c)).map(|c| c.to_string()))
    }

    /// The browser command when one is configured (`None` = the
    /// `x-scheme-handler/https` default, through the desktop portal).
    pub fn browser_command(&self) -> Option<String> {
        resolve_command(&self.browser)
    }
}

/// Whether `command` has a program to start: not empty, nor an empty word in quotes.
fn names_a_program(command: &str) -> bool {
    command_words(command).first().is_some_and(|program| !program.is_empty())
}

/// The command in `$TERMINAL`, if it holds one.
fn named_terminal() -> Option<String> {
    std::env::var("TERMINAL").ok().map(|terminal| terminal.trim().to_string()).filter(|terminal| names_a_program(terminal))
}

/// Starts con from its desktop entry, if there is one.
fn con_command() -> Option<String> {
    find_desktop(CON_ENTRY).map(|entry| exec_program(&entry.exec)).filter(|command| names_a_program(command))
}

/// A desktop id (`foo.desktop` or `foo`) → the program of its `Exec`; any
/// other non-empty value is taken as a command. [`command_words`] splits it.
pub fn resolve_command(value: &str) -> Option<String> {
    let value = value.trim();
    if value.is_empty() {
        return None;
    }
    let id = value.strip_suffix(".desktop").unwrap_or(value);
    if let Some(entry) = find_desktop(&format!("{id}.desktop")) {
        return Some(exec_program(&entry.exec));
    }
    // The id of an app that is gone (`co.nowledge.con`) starts nothing.
    let is_id = id.split('.').count() >= DESKTOP_ID_PARTS && !id.contains(['/', ' ']);
    if is_id && !command_words(value).first().is_some_and(|program| on_path(program)) { None } else { Some(value.to_string()) }
}

/// A reverse-DNS desktop id has at least this many parts.
const DESKTOP_ID_PARTS: usize = 3;

/// The `Exec` line as a command: without field codes (`%u`, `%F`…), and
/// `%%` as the `%` it stands for. [`command_words`] splits it.
pub fn exec_program(exec: &str) -> String {
    exec_words(exec).iter().map(|word| quoted(word)).collect::<Vec<_>>().join(" ")
}

/// `word` as [`command_words`] reads it back, in quotes only if it needs them.
fn quoted(word: &str) -> String {
    if !word.is_empty() && !word.contains(|c: char| c == '"' || c.is_whitespace()) {
        return word.to_string();
    }
    let mut out = String::from("\"");
    for c in word.chars() {
        if matches!(c, '"' | '`' | '$' | '\\') {
            out.push('\\');
        }
        out.push(c);
    }
    out + "\""
}

/// `%f`, `%U`, …, but not `%%`.
fn is_field_code(word: &str) -> bool {
    word.len() == 2 && word.starts_with('%') && word != "%%"
}

/// Splits an `Exec` value into argv per the Desktop Entry spec: as
/// [`command_words`] does, then field codes (`%f`, `%U`, …) are dropped and
/// `%%` becomes `%`.
pub fn exec_words(exec: &str) -> Vec<String> {
    command_words(exec).into_iter().filter(|a| !is_field_code(a)).map(|a| a.replace("%%", "%")).collect()
}

/// Splits a command into argv: double quotes group, and inside them `\"`,
/// `\``, `\$` and `\\` escape. A `%` is an ordinary character.
pub fn command_words(exec: &str) -> Vec<String> {
    let mut args = Vec::new();
    let mut cur = String::new();
    let mut in_quotes = false;
    let mut has_token = false;
    let mut chars = exec.chars().peekable();
    while let Some(c) = chars.next() {
        match c {
            '"' => {
                in_quotes = !in_quotes;
                has_token = true;
            }
            '\\' if in_quotes => {
                if let Some(&n) = chars.peek()
                    && matches!(n, '"' | '`' | '$' | '\\')
                {
                    cur.push(n);
                    chars.next();
                } else {
                    cur.push(c);
                }
            }
            c if c.is_whitespace() && !in_quotes => {
                if has_token {
                    args.push(std::mem::take(&mut cur));
                    has_token = false;
                }
            }
            c => {
                cur.push(c);
                has_token = true;
            }
        }
    }
    if has_token {
        args.push(cur);
    }
    args
}

/// `terminal` with the flag that makes it run the command after it, when it
/// comes with options of its own and doesn't hold that flag already (alone
/// at its end, or before a command such as `env TERM=xterm`).
pub fn running_a_command(terminal: String) -> String {
    let words = command_words(&terminal);
    if words.len() < 2 || words[1..].iter().any(|word| matches!(word.as_str(), "-e" | "--")) {
        return terminal;
    }
    let program = Path::new(&words[0]).file_name().and_then(|name| name.to_str()).unwrap_or_default();
    let flag = match program {
        "gnome-terminal" => "--",
        // Its own options may come before `start`.
        "wezterm" if words[1..].iter().any(|word| word == "start") => "--",
        "wezterm" => "start --",
        _ => "-e",
    };
    format!("{} {flag}", terminal.trim())
}

// ── Desktop entries ─────────────────────────────────────────────────────────

/// The parts of a `.desktop` file Mandara needs.
#[derive(Clone, Debug, Default, PartialEq, Serialize)]
pub struct DesktopEntry {
    /// File name (`firefox.desktop`).
    pub id: String,
    pub name: String,
    pub exec: String,
    pub icon: String,
    pub comment: String,
    pub mime_types: Vec<String>,
    pub categories: Vec<String>,
    pub no_display: bool,
    pub hidden: bool,
    pub terminal: bool,
    #[serde(skip)]
    pub path: PathBuf,
}

/// A desktop entry's string value with its escapes decoded (`\\` is one
/// backslash, `\s` a space); any other `\x` stays as written.
pub fn unescaped(value: &str) -> String {
    let mut out = String::with_capacity(value.len());
    let mut chars = value.chars();
    while let Some(c) = chars.next() {
        if c != '\\' {
            out.push(c);
            continue;
        }
        match chars.next() {
            Some('\\') => out.push('\\'),
            Some('s') => out.push(' '),
            Some('t') => out.push('\t'),
            Some(other) => out.extend(['\\', other]),
            None => out.push('\\'),
        }
    }
    out
}

/// Parses the `[Desktop Entry]` group (unlocalized keys).
pub fn parse_desktop(id: &str, text: &str) -> DesktopEntry {
    let mut e = DesktopEntry { id: id.into(), ..Default::default() };
    let mut in_main = false;
    for line in text.lines() {
        let line = line.trim();
        if line.starts_with('[') {
            in_main = line == "[Desktop Entry]";
            continue;
        }
        if !in_main {
            continue;
        }
        let Some((k, v)) = line.split_once('=') else { continue };
        let (k, v) = (k.trim(), v.trim());
        let list = || v.split(';').map(str::trim).filter(|s| !s.is_empty()).map(String::from).collect::<Vec<_>>();
        match k {
            "Name" => e.name = v.into(),
            "Exec" => e.exec = unescaped(v),
            "Icon" => e.icon = v.into(),
            "Comment" => e.comment = v.into(),
            "MimeType" => e.mime_types = list(),
            "Categories" => e.categories = list(),
            "NoDisplay" => e.no_display = v == "true",
            "Hidden" => e.hidden = v == "true",
            "Terminal" => e.terminal = v == "true",
            _ => {}
        }
    }
    e
}

/// `applications/` folders, user first (earlier wins on duplicate ids).
pub fn application_dirs() -> Vec<PathBuf> {
    let mut dirs = Vec::new();
    if let Some(d) = dirs::data_dir() {
        dirs.push(d.join("applications"));
    }
    let system = std::env::var("XDG_DATA_DIRS").unwrap_or_else(|_| "/usr/local/share:/usr/share".into());
    dirs.extend(system.split(':').filter(|d| !d.is_empty()).map(|d| PathBuf::from(d).join("applications")));
    dirs
}

/// Every desktop entry in `dirs` (first occurrence of an id wins).
pub fn desktop_entries_in(dirs: &[PathBuf]) -> Vec<DesktopEntry> {
    let mut out: BTreeMap<String, DesktopEntry> = BTreeMap::new();
    for dir in dirs {
        let Ok(entries) = std::fs::read_dir(dir) else { continue };
        for f in entries.flatten() {
            let id = f.file_name().to_string_lossy().to_string();
            if !id.ends_with(".desktop") || out.contains_key(&id) {
                continue;
            }
            if let Ok(text) = std::fs::read_to_string(f.path()) {
                let mut e = parse_desktop(&id, &text);
                e.path = f.path();
                out.insert(id, e);
            }
        }
    }
    out.into_values().collect()
}

pub fn desktop_entries() -> Vec<DesktopEntry> {
    desktop_entries_in(&application_dirs())
}

pub fn find_desktop(id: &str) -> Option<DesktopEntry> {
    application_dirs().into_iter().map(|d| d.join(id)).find(|p| p.is_file()).and_then(|p| {
        let mut e = parse_desktop(id, &std::fs::read_to_string(&p).ok()?);
        e.path = p;
        Some(e)
    })
}

// ── Default apps (mimeapps.list) ────────────────────────────────────────────

/// A default-app category and the MIME types it sets together.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct AppCategory {
    pub id: &'static str,
    /// English label (translate it at display time).
    pub label: &'static str,
    pub icon: &'static str,
    /// The first type decides what is shown as current; all are written.
    pub mime_types: &'static [&'static str],
}

pub const APP_CATEGORIES: &[AppCategory] = &[
    AppCategory { id: "browser", label: tk("Web browser"), icon: "globe", mime_types: &["x-scheme-handler/https", "x-scheme-handler/http", "text/html", "application/xhtml+xml"] },
    AppCategory { id: "mail", label: tk("Email"), icon: "external", mime_types: &["x-scheme-handler/mailto"] },
    AppCategory { id: "files", label: tk("File manager"), icon: "folder", mime_types: &["inode/directory"] },
    AppCategory { id: "text", label: tk("Text editor"), icon: "note", mime_types: &["text/plain", "text/markdown", "application/x-shellscript"] },
    AppCategory { id: "image", label: tk("Images"), icon: "image", mime_types: &["image/png", "image/jpeg", "image/webp", "image/gif", "image/avif", "image/svg+xml"] },
    AppCategory { id: "video", label: tk("Videos"), icon: "play", mime_types: &["video/mp4", "video/x-matroska", "video/webm", "video/quicktime"] },
    AppCategory { id: "audio", label: tk("Music"), icon: "music", mime_types: &["audio/mpeg", "audio/flac", "audio/ogg", "audio/x-wav", "audio/mp4"] },
    AppCategory { id: "pdf", label: tk("Documents (PDF)"), icon: "note", mime_types: &["application/pdf"] },
    AppCategory { id: "archive", label: tk("Archives"), icon: "package", mime_types: &["application/zip", "application/x-7z-compressed", "application/x-tar", "application/gzip"] },
];

pub fn category(id: &str) -> Option<&'static AppCategory> {
    APP_CATEGORIES.iter().find(|c| c.id == id)
}

/// `$XDG_CONFIG_HOME/mimeapps.list`.
pub fn mimeapps_file() -> PathBuf {
    dirs::config_dir().unwrap_or_else(|| dirs::home_dir().unwrap_or_default().join(".config")).join("mimeapps.list")
}

const DEFAULTS_GROUP: &str = "[Default Applications]";

/// The `[Default Applications]` entries of a mimeapps.list text.
pub fn parse_defaults(text: &str) -> BTreeMap<String, Vec<String>> {
    let mut out = BTreeMap::new();
    let mut in_group = false;
    for line in text.lines() {
        let t = line.trim();
        if t.starts_with('[') {
            in_group = t == DEFAULTS_GROUP;
            continue;
        }
        if in_group && let Some((k, v)) = t.split_once('=') {
            out.insert(k.trim().to_string(), v.split(';').map(str::trim).filter(|s| !s.is_empty()).map(String::from).collect());
        }
    }
    out
}

/// The default desktop id for `mime` in the mimeapps.list at `path`.
pub fn default_for(path: &Path, mime: &str) -> Option<String> {
    let text = std::fs::read_to_string(path).ok()?;
    parse_defaults(&text).remove(mime).and_then(|v| v.into_iter().next())
}

/// `text` with `mime=desktop_id;` set in `[Default Applications]` for each
/// mime type. Existing keys are replaced in place; missing ones are added at
/// the end of the group (which is created at the end of the file when
/// absent). Everything else is preserved byte for byte.
pub fn set_defaults_text(text: &str, mimes: &[&str], desktop_id: &str) -> String {
    let mut lines: Vec<String> = text.lines().map(String::from).collect();
    let mut remaining: Vec<&str> = mimes.to_vec();
    let mut group: Option<(usize, usize)> = None; // (header index, last content index)
    let mut in_group = false;
    for (i, line) in lines.iter_mut().enumerate() {
        let t = line.trim().to_string();
        if t.starts_with('[') {
            in_group = t == DEFAULTS_GROUP;
            if in_group && group.is_none() {
                group = Some((i, i));
            }
            continue;
        }
        if !in_group {
            continue;
        }
        if !t.is_empty()
            && let Some(g) = group.as_mut()
        {
            g.1 = i;
        }
        if let Some((k, _)) = t.split_once('=')
            && let Some(pos) = remaining.iter().position(|m| *m == k.trim())
        {
            *line = format!("{}={desktop_id};", k.trim());
            remaining.remove(pos);
        }
    }
    if !remaining.is_empty() {
        let new: Vec<String> = remaining.iter().map(|m| format!("{m}={desktop_id};")).collect();
        match group {
            Some((_, last)) => {
                for (n, l) in new.into_iter().enumerate() {
                    lines.insert(last + 1 + n, l);
                }
            }
            None => {
                if lines.last().is_some_and(|l| !l.trim().is_empty()) {
                    lines.push(String::new());
                }
                lines.push(DEFAULTS_GROUP.into());
                lines.extend(new);
            }
        }
    }
    let mut out = lines.join("\n");
    if text.ends_with('\n') || text.is_empty() {
        out.push('\n');
    }
    out
}

/// Sets `desktop_id` as the default app of `category` in the mimeapps.list
/// at `path` (backed up once to `mimeapps.list.mandara-backup`).
pub fn set_default_at(path: &Path, category: &AppCategory, desktop_id: &str) -> Result<()> {
    set_types_at(path, category.mime_types, desktop_id)
}

fn set_types_at(path: &Path, mime_types: &[&str], desktop_id: &str) -> Result<()> {
    let desktop_id = desktop_id.trim();
    if !desktop_id.ends_with(".desktop") || desktop_id.contains(['/', ';', '\n']) {
        bail!("not a desktop id: {desktop_id:?}");
    }
    // Only a missing file starts empty: an unreadable or non-UTF-8 one must
    // not be replaced by just the new keys.
    let before = match std::fs::read_to_string(path) {
        Ok(text) => text,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => String::new(),
        Err(e) => return Err(e).with_context(|| format!("reading {}", path.display())),
    };
    let backup = path.with_extension("list.mandara-backup");
    if !before.is_empty() && !backup.exists() {
        std::fs::write(&backup, &before).with_context(|| format!("backing up {}", path.display()))?;
    }
    if let Some(dir) = path.parent() {
        std::fs::create_dir_all(dir)?;
    }
    crate::store::write_atomic(path, set_defaults_text(&before, mime_types, desktop_id).as_bytes())
}

pub fn set_default(category: &AppCategory, desktop_id: &str) -> Result<()> {
    set_default_for(&mimeapps_file(), &current_desktops(), category, desktop_id)
}

/// [`set_default_at`], and the same in the lists for these desktops only
/// (`kde-mimeapps.list`) where they already name an app for one of the
/// types: theirs is the one every app goes by.
fn set_default_for(path: &Path, desktops: &[String], category: &AppCategory, desktop_id: &str) -> Result<()> {
    set_default_at(path, category, desktop_id)?;
    for desktop in desktops {
        let own = path.with_file_name(format!("{}-mimeapps.list", desktop.to_lowercase()));
        let named = std::fs::read_to_string(&own).map(|text| parse_defaults(&text)).unwrap_or_default();
        let mime_types: Vec<&str> = category.mime_types.iter().copied().filter(|m| named.contains_key(*m)).collect();
        if !mime_types.is_empty() {
            set_types_at(&own, &mime_types, desktop_id)?;
        }
    }
    Ok(())
}

/// What opens each of `mimes` in every app that asks the system: the first
/// app that can be started the lists name for it, this desktop's own before
/// the rest.
pub fn defaults_for(mimes: &[&str]) -> Vec<Option<String>> {
    let lists: Vec<_> = crate::open::mimeapps_chain(&current_desktops(), &crate::open::data_dirs()).iter().filter_map(|p| std::fs::read_to_string(p).ok()).map(|text| parse_defaults(&text)).collect();
    let dirs = application_dirs();
    let installed = |id: &&String| crate::open::entry_in(&dirs, id).is_some();
    mimes.iter().map(|mime| lists.iter().filter_map(|list| list.get(*mime)).flatten().find(installed).cloned()).collect()
}

/// Stops naming `desktop_id` as the default of anything in the list at
/// `path`: the app is being removed. Other apps named beside it stay; a
/// type left with none loses its line.
pub fn forget_default_at(path: &Path, desktop_id: &str) -> Result<()> {
    let text = match std::fs::read_to_string(path) {
        Ok(text) if text.contains(desktop_id) => text,
        Ok(_) => return Ok(()),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(()),
        Err(e) => return Err(e).with_context(|| format!("reading {}", path.display())),
    };
    let mut in_group = false;
    let mut out = String::with_capacity(text.len());
    for line in text.split_inclusive('\n') {
        if line.trim_start().starts_with('[') {
            in_group = line.trim() == DEFAULTS_GROUP;
        }
        match line.split_once('=') {
            Some((mime, apps)) if in_group && apps.split(';').any(|id| id.trim() == desktop_id) => {
                let rest: Vec<&str> = apps.split(';').map(str::trim).filter(|id| !id.is_empty() && *id != desktop_id).collect();
                if !rest.is_empty() {
                    out.push_str(&format!("{mime}={};\n", rest.join(";")));
                }
            }
            _ => out.push_str(line),
        }
    }
    if out == text { Ok(()) } else { crate::store::write_atomic(path, out.as_bytes()) }
}

/// Apps that declare a MIME type of `category`, by name.
pub fn candidates<'a>(entries: &'a [DesktopEntry], category: &AppCategory) -> Vec<&'a DesktopEntry> {
    let mut out: Vec<&DesktopEntry> = entries.iter().filter(|e| !e.hidden && e.mime_types.iter().any(|m| category.mime_types.contains(&m.as_str()))).collect();
    out.sort_by_key(|e| e.name.to_lowercase());
    out
}

// ── Autostart ───────────────────────────────────────────────────────────────

/// Where an autostart entry comes from.
#[derive(Copy, Clone, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "kebab-case")]
pub enum AutostartOrigin {
    /// `~/.config/autostart` only.
    User,
    /// `/etc/xdg/autostart` (possibly overridden by a user copy).
    System,
}

#[derive(Clone, Debug, PartialEq, Serialize)]
pub struct AutostartEntry {
    pub id: String,
    pub name: String,
    pub exec: String,
    pub icon: String,
    pub comment: String,
    pub enabled: bool,
    pub origin: AutostartOrigin,
    /// Created by Mandara (may be removed).
    pub mandara: bool,
    /// Limited to some desktops (`OnlyShowIn=GNOME;`) and so skipped by
    /// other sessions' autostart runners.
    pub only_show_in: Vec<String>,
    /// Desktops that skip it (`NotShowIn=KDE;`).
    pub not_show_in: Vec<String>,
    /// Started only when this program exists (`TryExec=`).
    pub try_exec: String,
}

const MANDARA_CREATED: &str = "X-Mandara-Created=true";

/// The autostart folders: `(user, system)`.
pub fn autostart_dirs() -> (PathBuf, Vec<PathBuf>) {
    let user = dirs::config_dir().unwrap_or_else(|| dirs::home_dir().unwrap_or_default().join(".config")).join("autostart");
    let system = std::env::var("XDG_CONFIG_DIRS").unwrap_or_else(|_| "/etc/xdg".into());
    (user, system.split(':').filter(|d| !d.is_empty()).map(|d| PathBuf::from(d).join("autostart")).collect())
}

fn only_show_in(text: &str) -> Vec<String> {
    desktop_list(text, "OnlyShowIn")
}

/// A `;`-separated key of the `[Desktop Entry]` group.
fn desktop_list(text: &str, key: &str) -> Vec<String> {
    main_key(text, key).map(|v| v.split(';').filter(|s| !s.is_empty()).map(String::from).collect()).unwrap_or_default()
}

impl AutostartEntry {
    /// Whether a session whose `XDG_CURRENT_DESKTOP` is `desktops` starts
    /// it (`OnlyShowIn` / `NotShowIn`, compared case-insensitively).
    pub fn shown_in(&self, desktops: &[String]) -> bool {
        let has = |list: &[String]| list.iter().any(|d| desktops.iter().any(|x| x.eq_ignore_ascii_case(d)));
        (self.only_show_in.is_empty() || has(&self.only_show_in)) && !has(&self.not_show_in)
    }
}

/// The autostart entries a login should start, in order: enabled, meant
/// for this desktop, with a command, and whose `TryExec` program exists.
pub fn autostart_to_run<'a>(entries: &'a [AutostartEntry], desktops: &[String], program_exists: impl Fn(&str) -> bool) -> Vec<&'a AutostartEntry> {
    entries
        .iter()
        .filter(|e| e.enabled && e.shown_in(desktops) && !e.exec.trim().is_empty())
        .filter(|e| e.try_exec.trim().is_empty() || program_exists(e.try_exec.trim()))
        .collect()
}

/// `XDG_CURRENT_DESKTOP` as a list (`Hyprland`, `mango:wlroots`).
pub fn current_desktops() -> Vec<String> {
    std::env::var("XDG_CURRENT_DESKTOP").unwrap_or_default().split(':').filter(|d| !d.is_empty()).map(String::from).collect()
}

/// Autostart entries. A file replaces the ones of the same id in the
/// folders after its own: yours the system's, and a system folder those
/// later in `XDG_CONFIG_DIRS`.
pub fn autostart_entries_in(user: &Path, system: &[PathBuf]) -> Vec<AutostartEntry> {
    let mut out: BTreeMap<String, AutostartEntry> = BTreeMap::new();
    let read = |dir: &Path, origin: AutostartOrigin, out: &mut BTreeMap<String, AutostartEntry>| {
        let Ok(files) = std::fs::read_dir(dir) else { return };
        for f in files.flatten() {
            let id = f.file_name().to_string_lossy().to_string();
            if !id.ends_with(".desktop") {
                continue;
            }
            let Ok(text) = std::fs::read_to_string(f.path()) else { continue };
            let e = parse_desktop(&id, &text);
            let gnome_off = text.lines().any(|l| l.trim() == "X-GNOME-Autostart-enabled=false");
            let entry = AutostartEntry {
                id: id.clone(),
                name: e.name,
                exec: e.exec,
                icon: e.icon,
                comment: e.comment,
                enabled: !e.hidden && !gnome_off,
                origin,
                mandara: text.contains(MANDARA_CREATED),
                only_show_in: only_show_in(&text),
                not_show_in: desktop_list(&text, "NotShowIn"),
                try_exec: main_key(&text, "TryExec").unwrap_or_default().to_string(),
            };
            let entry = match out.remove(&id) {
                // Still "System": it can't be removed, only turned off. The
                // file that replaces it may leave out the command and what
                // describes it.
                Some(replaced) => AutostartEntry {
                    try_exec: if entry.exec.is_empty() && entry.try_exec.is_empty() { replaced.try_exec } else { entry.try_exec },
                    exec: if entry.exec.is_empty() { replaced.exec } else { entry.exec },
                    name: if entry.name.is_empty() { replaced.name } else { entry.name },
                    icon: if entry.icon.is_empty() { replaced.icon } else { entry.icon },
                    comment: if entry.comment.is_empty() { replaced.comment } else { entry.comment },
                    origin: replaced.origin,
                    ..entry
                },
                None => entry,
            };
            out.insert(id, entry);
        }
    };
    for dir in system.iter().rev() {
        read(dir, AutostartOrigin::System, &mut out);
    }
    read(user, AutostartOrigin::User, &mut out);
    let mut list: Vec<AutostartEntry> = out.into_values().collect();
    for e in list.iter_mut().filter(|e| e.name.is_empty()) {
        e.name = e.id.trim_end_matches(".desktop").to_string();
    }
    list.sort_by_key(|e| e.name.to_lowercase());
    list
}

pub fn autostart_entries() -> Vec<AutostartEntry> {
    let (user, system) = autostart_dirs();
    autostart_entries_in(&user, &system)
}

/// The value of `key` in `[Desktop Entry]` as it is written, unless empty.
fn main_key<'a>(text: &'a str, key: &str) -> Option<&'a str> {
    let main = text.lines().map(str::trim).skip_while(|l| *l != "[Desktop Entry]").skip(1).take_while(|l| !l.starts_with('['));
    main.filter_map(|l| l.split_once('=')).find(|(k, _)| k.trim() == key).map(|(_, v)| v.trim()).filter(|v| !v.is_empty())
}

/// `text` with `key=value` set in `[Desktop Entry]` (replaced in place, or
/// appended to the group).
fn set_key(text: &str, key: &str, value: &str) -> String {
    let mut lines: Vec<String> = text.lines().map(String::from).collect();
    let mut in_main = false;
    let mut last_main = None;
    for (i, line) in lines.iter_mut().enumerate() {
        let t = line.trim().to_string();
        if t.starts_with('[') {
            in_main = t == "[Desktop Entry]";
            if in_main {
                last_main = Some(i);
            }
            continue;
        }
        if in_main {
            if !t.is_empty() {
                last_main = Some(i);
            }
            if t.split_once('=').is_some_and(|(k, _)| k.trim() == key) {
                *line = format!("{key}={value}");
                return lines.join("\n") + "\n";
            }
        }
    }
    match last_main {
        Some(i) => lines.insert(i + 1, format!("{key}={value}")),
        None => {
            lines.insert(0, "[Desktop Entry]".into());
            lines.insert(1, format!("{key}={value}"));
        }
    }
    lines.join("\n") + "\n"
}

/// Enables or disables autostart entry `id` by its `Hidden=` key, in the
/// user folder (a system entry gets a user override copy).
pub fn set_autostart_enabled_in(user: &Path, system: &[PathBuf], id: &str, enabled: bool) -> Result<()> {
    check_autostart_id(id)?;
    let target = user.join(id);
    // (The list leaves out a file that can't be read, and so does this.)
    let mut provided = system.iter().filter_map(|d| std::fs::read_to_string(d.join(id)).ok());
    let mut text = match target.is_file() {
        true => std::fs::read_to_string(&target).with_context(|| format!("reading {}", target.display()))?,
        false => provided.next().with_context(|| format!("no autostart entry {id}"))?,
    };
    // One without a command gets the one the list shows (see
    // `autostart_entries_in`), and what else an entry needs for the other
    // programs that start these.
    if enabled && main_key(&text, "Exec").is_none() {
        for lower in provided {
            let command: &[&str] = if main_key(&text, "Exec").is_none() { &["TryExec", "Exec"] } else { &[] };
            for key in ["Type", "Name"].iter().chain(command) {
                if let (None, Some(value)) = (main_key(&text, key), main_key(&lower, key)) {
                    text = set_key(&text, key, value);
                }
            }
        }
    }
    let mut updated = set_key(&text, "Hidden", if enabled { "false" } else { "true" });
    if text.lines().any(|l| l.trim().starts_with("X-GNOME-Autostart-enabled=")) {
        updated = set_key(&updated, "X-GNOME-Autostart-enabled", if enabled { "true" } else { "false" });
    }
    std::fs::create_dir_all(user)?;
    crate::store::write_atomic(&target, updated.as_bytes())
}

pub fn set_autostart_enabled(id: &str, enabled: bool) -> Result<()> {
    let (user, system) = autostart_dirs();
    set_autostart_enabled_in(&user, &system, id, enabled)
}

/// An autostart id is a bare `*.desktop` file name: never a path.
fn check_autostart_id(id: &str) -> Result<()> {
    if id.contains(['/', '\0']) || id.contains("..") || !id.ends_with(".desktop") {
        bail!("not an autostart entry id: {id:?}");
    }
    Ok(())
}

/// A file-name-safe id from a name (`My Script` → `my-script`).
fn slug(name: &str) -> String {
    let s: String = name.chars().map(|c| if c.is_ascii_alphanumeric() { c.to_ascii_lowercase() } else { '-' }).collect();
    let s = s.split('-').filter(|p| !p.is_empty()).collect::<Vec<_>>().join("-");
    if s.is_empty() { "entry".into() } else { s }
}

/// Adds an autostart entry: a copy of the app `desktop_id`, or a command
/// (`name` + `command`). Returns the new id. Never overwrites a file.
pub fn add_autostart_in(user: &Path, apps: &[PathBuf], what: &AutostartNew) -> Result<String> {
    std::fs::create_dir_all(user)?;
    let (id, text) = match what {
        AutostartNew::App(desktop_id) => {
            check_autostart_id(desktop_id)?;
            let source = apps.iter().map(|d| d.join(desktop_id)).find(|p| p.is_file()).with_context(|| format!("no app {desktop_id}"))?;
            let text = std::fs::read_to_string(&source)?;
            (desktop_id.clone(), set_key(&set_key(&text, "Hidden", "false"), "X-Mandara-Created", "true"))
        }
        AutostartNew::Command { name, command } => {
            if command.trim().is_empty() {
                bail!("the command is empty");
            }
            let name = if name.trim().is_empty() { command.split_whitespace().next().unwrap_or("command").to_string() } else { name.trim().to_string() };
            let text = format!("[Desktop Entry]\nType=Application\nName={name}\nExec={}\nTerminal=false\n{MANDARA_CREATED}\n", command.trim());
            (format!("{}.desktop", slug(&name)), text)
        }
    };
    let base = id.trim_end_matches(".desktop").to_string();
    let mut id = id;
    let mut n = 1;
    while user.join(&id).exists() {
        n += 1;
        id = format!("{base}-{n}.desktop");
    }
    crate::store::write_atomic(&user.join(&id), text.as_bytes())?;
    Ok(id)
}

#[derive(Clone, Debug, PartialEq)]
pub enum AutostartNew {
    App(String),
    Command { name: String, command: String },
}

pub fn add_autostart(what: &AutostartNew) -> Result<String> {
    add_autostart_in(&autostart_dirs().0, &application_dirs(), what)
}

/// Removes an autostart entry Mandara created; others can only be disabled.
pub fn remove_autostart_in(user: &Path, id: &str) -> Result<()> {
    let path = user.join(id);
    if id.contains('/') {
        bail!("not an autostart entry id: {id:?}");
    }
    let text = std::fs::read_to_string(&path).with_context(|| format!("no autostart entry {id}"))?;
    if !text.contains(MANDARA_CREATED) {
        bail!("{id} wasn't added by Mandara; disable it instead");
    }
    std::fs::remove_file(&path)?;
    Ok(())
}

pub fn remove_autostart(id: &str) -> Result<()> {
    remove_autostart_in(&autostart_dirs().0, id)
}

#[cfg(test)]
mod tests {
    use super::*;

    const MIMEAPPS: &str = "# my associations\n[Added Associations]\ntext/plain=org.gnome.TextEditor.desktop;\n\n[Default Applications]\n# keep me\nx-scheme-handler/https=firefox.desktop;\nimage/png=org.gnome.Loupe.desktop;\n\n[Removed Associations]\nvideo/mp4=vlc.desktop;\n";

    #[test]
    fn mimeapps_edit_preserves_everything_else() {
        let browser = category("browser").unwrap();
        let out = set_defaults_text(MIMEAPPS, browser.mime_types, "zen.desktop");
        assert!(out.starts_with("# my associations\n[Added Associations]\ntext/plain=org.gnome.TextEditor.desktop;\n\n[Default Applications]\n# keep me\nx-scheme-handler/https=zen.desktop;\n"));
        assert!(out.contains("image/png=org.gnome.Loupe.desktop;"));
        assert!(out.ends_with("[Removed Associations]\nvideo/mp4=vlc.desktop;\n"), "{out}");
        let defaults = parse_defaults(&out);
        for m in browser.mime_types {
            assert_eq!(defaults[*m], vec!["zen.desktop"], "{m}");
        }
        // New keys land inside the group, before the blank separator.
        let group = out.split("[Removed Associations]").next().unwrap();
        assert!(group.trim_end().ends_with("application/xhtml+xml=zen.desktop;"), "{group}");
        // Idempotent.
        assert_eq!(set_defaults_text(&out, browser.mime_types, "zen.desktop"), out);
    }

    #[test]
    fn mimeapps_group_is_created_when_missing() {
        let out = set_defaults_text("[Added Associations]\na/b=x.desktop;\n", &["inode/directory"], "thunar.desktop");
        assert_eq!(out, "[Added Associations]\na/b=x.desktop;\n\n[Default Applications]\ninode/directory=thunar.desktop;\n");
        assert_eq!(set_defaults_text("", &["a/b"], "x.desktop"), "[Default Applications]\na/b=x.desktop;\n");
    }

    #[test]
    fn set_default_backs_up_once_and_validates() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("mimeapps.list");
        std::fs::write(&path, MIMEAPPS).unwrap();
        let files = category("files").unwrap();
        set_default_at(&path, files, "thunar.desktop").unwrap();
        set_default_at(&path, files, "nautilus.desktop").unwrap();
        assert_eq!(std::fs::read_to_string(dir.path().join("mimeapps.list.mandara-backup")).unwrap(), MIMEAPPS);
        assert_eq!(default_for(&path, "inode/directory").as_deref(), Some("nautilus.desktop"));
        assert!(set_default_at(&path, files, "../evil").is_err());
    }

    /// Plasma goes by `kde-mimeapps.list` first: a choice made only in
    /// `mimeapps.list` changed nothing there.
    #[test]
    fn a_desktops_own_list_gets_the_choice_where_it_has_one() {
        let dir = tempfile::tempdir().unwrap();
        let (path, kde) = (dir.path().join("mimeapps.list"), dir.path().join("kde-mimeapps.list"));
        let desktops = ["KDE".to_string()];
        let files = category("files").unwrap();
        set_default_for(&path, &desktops, files, "a.desktop").unwrap();
        assert!(!kde.exists(), "none is made");
        let others = "[Default Applications]\nimage/png=gwenview.desktop;\n";
        std::fs::write(&kde, others).unwrap();
        set_default_for(&path, &desktops, files, "b.desktop").unwrap();
        assert_eq!(std::fs::read_to_string(&kde).unwrap(), others, "nothing about folders there");
        std::fs::write(&kde, format!("{others}inode/directory=kitty-open.desktop;\n")).unwrap();
        set_default_for(&path, &desktops, files, "pcmanfm.desktop").unwrap();
        for list in [&path, &kde] {
            assert_eq!(default_for(list, "inode/directory").as_deref(), Some("pcmanfm.desktop"));
        }
        assert_eq!(default_for(&kde, "image/png").as_deref(), Some("gwenview.desktop"));
        assert!(std::fs::read_to_string(dir.path().join("kde-mimeapps.list.mandara-backup")).unwrap().contains("kitty-open"));
    }

    #[test]
    fn a_removed_app_is_no_default_any_more() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("mimeapps.list");
        forget_default_at(&path, "a.desktop").unwrap();
        assert!(!path.exists());
        std::fs::write(&path, "# mine\n[Added Associations]\nx/y=a.desktop;\n[Default Applications]\ninode/directory=a.desktop;\nx/y=a.desktop;b.desktop\nx/z=aa.desktop\n").unwrap();
        forget_default_at(&path, "a.desktop").unwrap();
        assert_eq!(std::fs::read_to_string(&path).unwrap(), "# mine\n[Added Associations]\nx/y=a.desktop;\n[Default Applications]\nx/y=b.desktop;\nx/z=aa.desktop\n");
    }

    #[test]
    fn set_default_never_replaces_a_file_it_cannot_read() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("mimeapps.list");
        let bytes = b"[Default Applications]\ninode/directory=\xff\xfe.desktop;\n";
        std::fs::write(&path, bytes).unwrap();
        assert!(set_default_at(&path, category("files").unwrap(), "thunar.desktop").is_err());
        assert_eq!(std::fs::read(&path).unwrap(), bytes, "a non-UTF-8 file is left alone");
        assert!(!dir.path().join("mimeapps.list.mandara-backup").exists());
        // A missing file still starts empty.
        let fresh = dir.path().join("new/mimeapps.list");
        set_default_at(&fresh, category("files").unwrap(), "thunar.desktop").unwrap();
        assert_eq!(default_for(&fresh, "inode/directory").as_deref(), Some("thunar.desktop"));
    }

    /// skwir's own desktop entries (v0.9.3): the app, and its file viewer.
    const SKWIR: &str = "[Desktop Entry]\nType=Application\nName=skwir\nGenericName=File Manager\nComment=Browse, find and organize your files\nExec=skwir %f\nIcon=org.skwir.skwir\nTerminal=false\nStartupNotify=true\nStartupWMClass=org.skwir.skwir\nCategories=System;FileTools;FileManager;\nMimeType=inode/directory;\nKeywords=files;folders;browser;tags;search;\n";
    const SKWIR_VIEW: &str = "[Desktop Entry]\nType=Application\nName=skwir view\nGenericName=File Viewer\nExec=skwir view %F\nIcon=org.skwir.skwir\nNoDisplay=true\nCategories=Utility;Viewer;\nMimeType=application/octet-stream;\n";

    #[test]
    fn skwir_is_offered_and_set_as_the_file_manager() {
        let dir = tempfile::tempdir().unwrap();
        let apps = dir.path().join("applications");
        std::fs::create_dir_all(&apps).unwrap();
        let files = category("files").unwrap();
        std::fs::write(apps.join("org.gnome.Nautilus.desktop"), "[Desktop Entry]\nName=Files\nExec=nautilus %U\nCategories=GNOME;Utility;Core;FileManager;\nMimeType=inode/directory;\n").unwrap();
        // Not installed: nothing about skwir is offered.
        let before = desktop_entries_in(std::slice::from_ref(&apps));
        assert_eq!(candidates(&before, files).iter().map(|e| e.id.as_str()).collect::<Vec<_>>(), ["org.gnome.Nautilus.desktop"]);
        std::fs::write(apps.join("org.skwir.skwir.desktop"), SKWIR).unwrap();
        std::fs::write(apps.join("org.skwir.skwir.view.desktop"), SKWIR_VIEW).unwrap();
        let entries = desktop_entries_in(std::slice::from_ref(&apps));
        let offered: Vec<&str> = candidates(&entries, files).iter().map(|e| e.id.as_str()).collect();
        assert_eq!(offered, ["org.gnome.Nautilus.desktop", "org.skwir.skwir.desktop"], "the viewer opens files, not folders");
        let skwir = entries.iter().find(|e| e.id == "org.skwir.skwir.desktop").unwrap();
        assert_eq!((skwir.name.as_str(), exec_program(&skwir.exec).as_str()), ("skwir", "skwir"));
        assert!(skwir.categories.iter().any(|c| c == "FileManager"));
        // Choosing it sets folders the same way as any other file manager.
        let list = dir.path().join("mimeapps.list");
        set_default_at(&list, files, &skwir.id).unwrap();
        assert_eq!(default_for(&list, "inode/directory").as_deref(), Some("org.skwir.skwir.desktop"));
        assert_eq!(std::fs::read_to_string(&list).unwrap(), "[Default Applications]\ninode/directory=org.skwir.skwir.desktop;\n");
        // No other category offers it.
        for other in APP_CATEGORIES.iter().filter(|c| c.id != "files") {
            assert!(candidates(&entries, other).iter().all(|e| !e.id.starts_with("org.skwir.")), "{}", other.id);
        }
    }

    #[test]
    fn autostart_ids_are_bare_desktop_file_names() {
        let dir = tempfile::tempdir().unwrap();
        let (user, apps) = (dir.path().join("autostart"), dir.path().join("applications"));
        std::fs::create_dir_all(&apps).unwrap();
        std::fs::write(dir.path().join("secret.desktop"), "[Desktop Entry]\nName=Secret\nExec=x\n").unwrap();
        for id in ["../secret.desktop", "a/../../secret.desktop", "..desktop", "plain"] {
            assert!(add_autostart_in(&user, std::slice::from_ref(&apps), &AutostartNew::App(id.into())).is_err(), "{id}");
        }
        assert!(!user.join("secret.desktop").exists());
    }

    #[test]
    fn parses_desktop_entries_and_candidates() {
        let e = parse_desktop("firefox.desktop", "[Desktop Entry]\nName=Firefox\nName[ar]=فايرفوكس\nExec=firefox %u\nMimeType=text/html;x-scheme-handler/https;\n\n[Desktop Action new]\nName=New Window\nExec=firefox --new-window\n");
        assert_eq!(e.name, "Firefox");
        assert_eq!(exec_program(&e.exec), "firefox");
        let entries = vec![e, parse_desktop("vlc.desktop", "[Desktop Entry]\nName=VLC\nMimeType=video/mp4;\n")];
        let browsers = candidates(&entries, category("browser").unwrap());
        assert_eq!(browsers.len(), 1);
        assert_eq!(browsers[0].id, "firefox.desktop");
    }

    #[test]
    fn autostart_toggle_add_remove_in_a_sandbox() {
        let dir = tempfile::tempdir().unwrap();
        let (user, system, apps) = (dir.path().join("autostart"), dir.path().join("xdg/autostart"), dir.path().join("applications"));
        std::fs::create_dir_all(&system).unwrap();
        std::fs::create_dir_all(&apps).unwrap();
        let sys_text = "[Desktop Entry]\nName=Tracker\nExec=tracker-miner\nX-GNOME-Autostart-enabled=true\n";
        std::fs::write(system.join("tracker.desktop"), sys_text).unwrap();
        std::fs::write(apps.join("ghostty.desktop"), "[Desktop Entry]\nName=Ghostty\nExec=ghostty\n").unwrap();
        let systems = vec![system.clone()];
        let list = autostart_entries_in(&user, &systems);
        assert_eq!(list.len(), 1);
        assert!(list[0].enabled && list[0].origin == AutostartOrigin::System);
        // Disabling writes a user override; the system file is untouched.
        set_autostart_enabled_in(&user, &systems, "tracker.desktop", false).unwrap();
        assert_eq!(std::fs::read_to_string(system.join("tracker.desktop")).unwrap(), sys_text);
        let over = std::fs::read_to_string(user.join("tracker.desktop")).unwrap();
        assert!(over.contains("Hidden=true") && over.contains("X-GNOME-Autostart-enabled=false"), "{over}");
        assert!(!autostart_entries_in(&user, &systems)[0].enabled);
        set_autostart_enabled_in(&user, &systems, "tracker.desktop", true).unwrap();
        assert!(autostart_entries_in(&user, &systems)[0].enabled);
        // Adding an app and a command.
        let id = add_autostart_in(&user, std::slice::from_ref(&apps), &AutostartNew::App("ghostty.desktop".into())).unwrap();
        assert_eq!(id, "ghostty.desktop");
        let cmd = add_autostart_in(&user, std::slice::from_ref(&apps), &AutostartNew::Command { name: "Sync notes".into(), command: "rclone sync a b".into() }).unwrap();
        assert_eq!(cmd, "sync-notes.desktop");
        let again = add_autostart_in(&user, std::slice::from_ref(&apps), &AutostartNew::Command { name: "Sync notes".into(), command: "x".into() }).unwrap();
        assert_eq!(again, "sync-notes-2.desktop", "never overwrites");
        let list = autostart_entries_in(&user, &systems);
        assert_eq!(list.iter().filter(|e| e.mandara).count(), 3);
        // Only Mandara's own entries can be removed.
        remove_autostart_in(&user, &cmd).unwrap();
        assert!(remove_autostart_in(&user, "tracker.desktop").is_err());
        assert!(user.join("tracker.desktop").exists());
    }

    /// Which entries a login starts: the Studio toggle (`Hidden=`), the
    /// desktop filters and `TryExec`, all from files in a sandbox.
    #[test]
    fn autostart_run_list_follows_toggles_desktops_and_try_exec() {
        let dir = tempfile::tempdir().unwrap();
        let (user, system) = (dir.path().join("autostart"), dir.path().join("xdg/autostart"));
        std::fs::create_dir_all(&system).unwrap();
        let write = |name: &str, body: &str| std::fs::write(system.join(name), format!("[Desktop Entry]\nType=Application\nName={name}\n{body}")).unwrap();
        write("plain.desktop", "Exec=plain --tray\n");
        write("gnome-only.desktop", "Exec=g\nOnlyShowIn=GNOME;\n");
        write("not-mango.desktop", "Exec=n\nNotShowIn=mango;KDE;\n");
        write("for-mango.desktop", "Exec=m\nOnlyShowIn=MANGO;\n");
        write("missing.desktop", "Exec=missing\nTryExec=/nonexistent/missing\n");
        write("present.desktop", "Exec=present\nTryExec=sh\n");
        write("off.desktop", "Exec=off\nX-GNOME-Autostart-enabled=false\n");
        write("no-exec.desktop", "\n");
        let systems = vec![system.clone()];
        set_autostart_enabled_in(&user, &systems, "plain.desktop", false).unwrap();
        let entries = autostart_entries_in(&user, &systems);
        let desktops = vec!["mango".to_string(), "wlroots".to_string()];
        let exists = |p: &str| p == "sh";
        let ids = |list: Vec<&AutostartEntry>| list.into_iter().map(|e| e.id.clone()).collect::<Vec<_>>();
        assert_eq!(ids(autostart_to_run(&entries, &desktops, exists)), ["for-mango.desktop", "present.desktop"]);
        set_autostart_enabled_in(&user, &systems, "plain.desktop", true).unwrap();
        let entries = autostart_entries_in(&user, &systems);
        assert!(ids(autostart_to_run(&entries, &desktops, exists)).iter().any(|i| i == "plain.desktop"), "turning it back on in Studio starts it");
        assert!(ids(autostart_to_run(&entries, &["GNOME".into()], exists)).iter().any(|i| i == "gnome-only.desktop"));
        assert!(!AppsConfig::default().run_autostart, "opt-in: compositor configs often start the same apps");
    }

    /// A file of the same name replaces a system entry as a whole, from the
    /// folder that comes first.
    #[test]
    fn your_autostart_entry_replaces_the_system_one() {
        let dir = tempfile::tempdir().unwrap();
        let (user, first, second) = (dir.path().join("autostart"), dir.path().join("first"), dir.path().join("second"));
        let write = |dir: &Path, name: &str, body: &str| {
            std::fs::create_dir_all(dir).unwrap();
            std::fs::write(dir.join(name), format!("[Desktop Entry]\nType=Application\n{body}")).unwrap();
        };
        let systems = vec![first.clone(), second.clone()];
        let entry = |id: &str| autostart_entries_in(&user, &systems).into_iter().find(|e| e.id == id).unwrap();
        write(&second, "ime.desktop", "Name=Input\nIcon=ime\nExec=/usr/bin/ime\nOnlyShowIn=KDE;\nTryExec=/nonexistent/ime\n");
        write(&user, "ime.desktop", "Name=My input\nExec=ime --disable cloud\nHidden=false\n");
        let ime = entry("ime.desktop");
        assert_eq!((ime.name.as_str(), ime.exec.as_str(), ime.origin), ("My input", "ime --disable cloud", AutostartOrigin::System));
        assert_eq!(ime.icon, "ime", "what yours leaves out is still shown");
        assert_eq!(autostart_to_run(&[ime], &["Hyprland".into()], |_| false).len(), 1, "with its own rules");

        write(&second, "agent.desktop", "Name=Agent\nExec=agent --old\n");
        write(&first, "agent.desktop", "Name=Agent\nExec=agent --new\n");
        assert_eq!(entry("agent.desktop").exec, "agent --new", "the first folder in XDG_CONFIG_DIRS wins");

        // One without a command starts the system's, by its own rules, and
        // keeps all it says when it's turned on.
        write(&user, "agent.desktop", "OnlyShowIn=GNOME;\n");
        let own = entry("agent.desktop");
        assert!(own.enabled && own.exec == "agent --new" && !own.shown_in(&["Hyprland".into()]), "{own:?}");
        write(&user, "agent.desktop", "# mine\nName=My agent\nOnlyShowIn=GNOME;\nHidden=true\n\n[Desktop Action x]\nExec=other\n");
        assert!(!entry("agent.desktop").enabled);
        set_autostart_enabled_in(&user, &systems, "agent.desktop", true).unwrap();
        let on = entry("agent.desktop");
        assert!(on.enabled && on.exec == "agent --new" && on.name == "My agent" && on.only_show_in == ["GNOME"], "{on:?}");
        let text = std::fs::read_to_string(user.join("agent.desktop")).unwrap();
        assert!(text.contains("# mine\n") && text.contains("Exec=other") && main_key(&text, "Exec") == Some("agent --new"), "{text}");
        std::fs::write(user.join("agent.desktop"), "[Desktop Entry]\nHidden=true\n").unwrap();
        set_autostart_enabled_in(&user, &systems, "agent.desktop", true).unwrap();
        let text = std::fs::read_to_string(user.join("agent.desktop")).unwrap();
        assert_eq!(["Type", "Name", "Exec", "Hidden"].map(|k| main_key(&text, k)), [Some("Application"), Some("Agent"), Some("agent --new"), Some("false")]);
        // The first folder's leaves out the command as well: the next one's
        // it is, as listed, whether you have a file of your own or not.
        write(&first, "sync.desktop", "Name=Sync\nTryExec=/first/sync\n");
        write(&second, "sync.desktop", "Name=Old sync\nExec=sync --run\nTryExec=/second/sync\n");
        for own in [Some("[Desktop Entry]\nHidden=true\n"), None] {
            let file = user.join("sync.desktop");
            own.map_or_else(|| std::fs::remove_file(&file), |own| std::fs::write(&file, own)).unwrap();
            let listed = entry("sync.desktop");
            set_autostart_enabled_in(&user, &systems, "sync.desktop", true).unwrap();
            let text = std::fs::read_to_string(&file).unwrap();
            let written = ["Type", "Name", "Exec", "TryExec"].map(|k| main_key(&text, k).unwrap_or_default());
            assert_eq!(written, ["Application", "Sync", "sync --run", "/first/sync"]);
            assert_eq!(written[1..], [listed.name.as_str(), &listed.exec, &listed.try_exec]);
        }
        // A file that can't be read is left out of the list, and never in the
        // way of the switch.
        for (broken, good) in [(&first, &second), (&second, &first)] {
            let id = "tray.desktop";
            write(good, id, "Name=Tray\nExec=tray\n");
            std::fs::write(broken.join(id), b"[Desktop Entry]\nName=\xff\nExec=broken\n").unwrap();
            for own in [true, false] {
                let file = user.join(id);
                if own { std::fs::write(&file, "[Desktop Entry]\nHidden=true\n").unwrap() } else { std::fs::remove_file(&file).unwrap() }
                set_autostart_enabled_in(&user, &systems, id, true).unwrap();
                assert!(entry(id).enabled && entry(id).exec == "tray");
            }
        }
        // Only the entry's own rules count, not those of its actions.
        write(&user, "ime.desktop", "Name=My input\nExec=ime\n\n[Desktop Action x]\nExec=other\nTryExec=/nonexistent\nOnlyShowIn=KDE;\nNotShowIn=Hyprland;\n");
        assert_eq!(autostart_to_run(&[entry("ime.desktop")], &["Hyprland".into()], |_| false).len(), 1);
        write(&user, "ime.desktop", "Name=My input\nExec=ime --disable cloud\n");
        // Yours keeps its command through the switch.
        set_autostart_enabled_in(&user, &systems, "ime.desktop", false).unwrap();
        set_autostart_enabled_in(&user, &systems, "ime.desktop", true).unwrap();
        assert_eq!(entry("ime.desktop").exec, "ime --disable cloud");
    }

    #[test]
    fn app_id_aliases() {
        assert!(glob_match("chrome-*-Default", "chrome-abc123-Default"));
        assert!(glob_match("steam_app_*", "steam_app_570"));
        assert!(!glob_match("steam_app_*", "xsteam_app_570"));
        assert!(glob_match("*.exe", "game.EXE"));
        assert!(glob_match("Code", "code"));
        assert!(!glob_match("Code", "code-oss"));
        let list = vec![AppIdAlias { pattern: "steam_app_*".into(), desktop: "steam.desktop".into() }, AppIdAlias { pattern: " ".into(), desktop: "x".into() }];
        assert_eq!(alias_for(&list, "steam_app_570"), Some("steam"));
        assert_eq!(alias_for(&list, "firefox"), None);
    }

    #[test]
    fn exec_field_codes_are_stripped() {
        assert_eq!(exec_program("thunar %F"), "thunar");
        assert_eq!(exec_program("env A=1 app --x %U"), "env A=1 app --x");
        assert_eq!(resolve_command("  "), None);
        assert_eq!(resolve_command("definitely-not-an-app-xyz").as_deref(), Some("definitely-not-an-app-xyz"));
        assert_eq!(resolve_command("org.example.definitely-gone"), None, "an app that is no longer installed");
        assert_eq!(resolve_command("/opt/a.b.c/term").as_deref(), Some("/opt/a.b.c/term"));
    }
    #[test]
    fn a_command_keeps_its_percents_and_an_entry_loses_its_field_codes() {
        assert_eq!(command_words("xterm -T %s 100%%"), ["xterm", "-T", "%s", "100%%"]);
        assert_eq!(exec_words("app --rate 100%% %f"), ["app", "--rate", "100%"]);
        assert_eq!(command_words(&exec_program(r#""/a 100%%/con" -x %U"#)), ["/a 100%/con", "-x"]);
        // Spaces inside quotes are the path's own, however many.
        assert_eq!(command_words(&exec_program(r#""/a  b/con" --terminal-only %U"#)), ["/a  b/con", "--terminal-only"]);
        assert_eq!(command_words(&exec_program(r#""/a \"b\" \$c/con""#)), [r#"/a "b" $c/con"#]);
        // An argument that is empty on purpose stays one.
        assert_eq!(command_words(&exec_program(r#"kitty --title "" %U"#)), ["kitty", "--title", ""]);
    }

    #[test]
    fn an_entrys_exec_is_decoded_before_it_is_split() {
        let exec = |line: &str| parse_desktop("x.desktop", &format!("[Desktop Entry]\nExec={line}\n")).exec;
        assert_eq!(command_words(&exec(r#""/cash \\$5/con" --terminal-only"#)), ["/cash $5/con", "--terminal-only"]);
        assert_eq!(command_words(&exec(r#""/back\\\\slash/con""#)), [r"/back\slash/con"]);
        // Escaped once only, as many entries are.
        assert_eq!(command_words(&exec(r#"sh -c "echo \"hi\"""#)), ["sh", "-c", r#"echo "hi""#]);
    }

    #[test]
    fn a_terminal_with_options_gets_the_flag_that_runs_a_command() {
        let run = |terminal: &str| running_a_command(terminal.into());
        assert_eq!(run("xterm"), "xterm", "a bare name gets its flag at launch");
        assert_eq!(run("xterm -fa Mono"), "xterm -fa Mono -e");
        assert_eq!(run("wezterm --config-file /a.lua"), "wezterm --config-file /a.lua start --");
        assert_eq!(run("wezterm --config-file /a.lua start"), "wezterm --config-file /a.lua start --");
        assert_eq!(run("gnome-terminal --wait --"), "gnome-terminal --wait --");
        // One that runs a command already runs the app through it.
        assert_eq!(run("kitty -e env TERM=xterm-256color"), "kitty -e env TERM=xterm-256color");
        assert_eq!(run("wezterm start -- env A=1"), "wezterm start -- env A=1");
    }
}
