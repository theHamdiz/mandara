//! Desktop applications: `.desktop` discovery, icon lookup, launching, and
//! a tiny calculator for the launcher.

pub mod changes;

use std::collections::HashMap;
use std::path::PathBuf;
use std::process::{Command, Stdio};

use mandara_i18n::tk;

#[derive(Clone, Debug, Default, PartialEq)]
pub struct App {
    pub id: String,
    pub name: String,
    pub comment: String,
    pub exec: String,
    pub icon: Option<PathBuf>,
    pub keywords: String,
    pub terminal: bool,
    /// `StartupWMClass`: the window app id when it differs from the id.
    pub wm_class: Option<String>,
    /// `[Desktop Action …]` groups listed in `Actions=`.
    pub actions: Vec<DesktopAction>,
    /// Where the entry was installed from.
    pub origin: AppOrigin,
    /// `Categories=`, e.g. `Development;IDE`.
    pub categories: String,
    /// Mandara's everyday words for the app ([`APP_SYNONYMS`]), lowercase and
    /// `;`-separated, stored exact-size; empty (no allocation) for most apps
    /// and while `[launcher] app_synonyms` is off.
    pub synonyms: Box<str>,
}

/// A desktop entry action (`New Window`, `New Private Window`).
#[derive(Clone, Debug, Default, PartialEq)]
pub struct DesktopAction {
    pub id: String,
    pub name: String,
    pub exec: String,
}

/// Packaging of an app, from where its desktop file lives.
#[derive(Copy, Clone, Debug, Default, PartialEq, Eq)]
pub enum AppOrigin {
    /// Installed by the system package manager.
    #[default]
    System,
    Flatpak,
    Snap,
    /// Desktop entries in `~/.local/share/applications` (AppImages,
    /// web apps, your own launchers).
    User,
    /// An AppImage (Exec points at a `.AppImage`).
    AppImage,
}

impl AppOrigin {
    /// Short badge text (`None` for system packages).
    pub fn badge(self) -> Option<&'static str> {
        match self {
            AppOrigin::System => None,
            AppOrigin::Flatpak => Some("Flatpak"),
            AppOrigin::Snap => Some("Snap"),
            AppOrigin::User => Some(mandara_i18n::tk("Local")),
            AppOrigin::AppImage => Some("AppImage"),
        }
    }

    /// Classifies a desktop file by its path and `Exec` line.
    pub fn of(path: &std::path::Path, exec: &str) -> Self {
        let p = path.to_string_lossy();
        if p.contains("/flatpak/exports/") || exec.split_whitespace().next().is_some_and(|w| w.ends_with("flatpak")) {
            AppOrigin::Flatpak
        } else if p.contains("/snapd/") || p.starts_with("/snap/") {
            AppOrigin::Snap
        } else if exec.to_ascii_lowercase().contains(".appimage") {
            AppOrigin::AppImage
        } else if dirs::data_dir().is_some_and(|d| path.starts_with(d.join("applications"))) {
            AppOrigin::User
        } else {
            AppOrigin::System
        }
    }
}

impl App {
    /// Text the fuzzy matcher scores against.
    pub fn haystack(&self) -> String {
        if self.synonyms.is_empty() {
            format!("{} {} {}", self.name, self.keywords, self.id)
        } else {
            format!("{} {} {} {}", self.name, self.keywords, self.id, self.synonyms)
        }
    }

    /// Whether `query` (lowercase, trimmed) is one of the app's synonyms.
    pub fn synonym_is(&self, query: &str) -> bool {
        !self.synonyms.is_empty() && self.synonyms.split(';').any(|word| word == query)
    }
}

/// Everyday words Mandara adds to an app's own name and keywords, by desktop
/// id (the file name without `.desktop`). Each word is an English catalog
/// key: the app answers to it in English and in Mandara's language, even
/// where its desktop entry isn't translated. More apps are a new row here.
pub const APP_SYNONYMS: &[(&str, &[&str])] = &[
    // skwir, Mandara's Files app.
    ("org.skwir.skwir", &[tk("Files"), tk("File manager"), tk("Folders")]),
    // Playhead, Mandara's Music app.
    ("playhead", &[tk("Music"), tk("Music player"), tk("Songs")]),
];

/// The synonym keys for desktop id `id` (empty for most apps).
pub fn synonyms_for(id: &str) -> &'static [&'static str] {
    APP_SYNONYMS.iter().find(|(app, _)| *app == id).map_or(&[], |(_, words)| words)
}

/// `words` in English and in `language`, lowercase and `;`-separated
/// (a translation equal to its English word is listed once).
fn synonym_text(words: &[&str], language: mandara_i18n::Lang) -> String {
    let mut out = String::new();
    let mut push = |word: &str| {
        let word = word.trim().to_lowercase();
        if !word.is_empty() && !out.split(';').any(|known| known == word) {
            if !out.is_empty() {
                out.push(';');
            }
            out.push_str(&word);
        }
    };
    for word in words {
        push(word);
    }
    for word in words {
        push(mandara_i18n::lookup(language, word).unwrap_or(word));
    }
    out
}

/// Gives the apps listed in [`APP_SYNONYMS`] their words in English and in
/// `language`. Only those apps allocate; every other app is left alone.
pub fn apply_synonyms(apps: &mut [App], language: mandara_i18n::Lang) {
    for app in apps {
        let words = synonyms_for(&app.id);
        if !words.is_empty() {
            app.synonyms = synonym_text(words, language).into_boxed_str();
        }
    }
}

/// Parses the `[Desktop Action <id>]` groups named in `Actions=`, in that
/// order, named in the language `lang` where the entry translates them
/// (actions without a name or command are skipped).
pub fn parse_desktop_actions(text: &str, lang: &str) -> Vec<DesktopAction> {
    let Some(entry) = parse_desktop_entry(text) else { return Vec::new() };
    let ids: Vec<&str> = entry.get("Actions").map(|a| a.split(';').map(str::trim).filter(|s| !s.is_empty()).collect()).unwrap_or_default();
    if ids.is_empty() {
        return Vec::new();
    }
    let translated = format!("Name[{lang}]");
    // Its name, its translated name and its command.
    let mut found: HashMap<String, [Option<String>; 3]> = HashMap::new();
    let mut current: Option<String> = None;
    for line in text.lines() {
        let line = line.trim();
        if line.starts_with('[') {
            current = line.strip_prefix("[Desktop Action ").and_then(|r| r.strip_suffix(']')).map(str::to_string);
            continue;
        }
        let (Some(id), Some((k, v))) = (current.as_ref(), line.split_once('=')) else { continue };
        let slot = found.entry(id.clone()).or_default();
        match k.trim() {
            "Name" if slot[0].is_none() => slot[0] = Some(v.trim().to_string()),
            k if k == translated && slot[1].is_none() => slot[1] = Some(v.trim().to_string()),
            "Exec" if slot[2].is_none() => slot[2] = Some(mandara_config::apps::unescaped(v.trim())),
            _ => {}
        }
    }
    ids.into_iter()
        .filter_map(|id| {
            let [name, translated, exec] = found.get(id)?;
            Some(DesktopAction { id: id.to_string(), name: translated.as_ref().or(name.as_ref())?.clone(), exec: exec.clone()? })
        })
        .collect()
}

fn data_dirs() -> Vec<PathBuf> {
    let mut dirs = Vec::new();
    if let Some(home) = dirs::data_dir() {
        dirs.push(home);
    }
    let system = std::env::var("XDG_DATA_DIRS").unwrap_or_else(|_| "/usr/local/share:/usr/share".into());
    dirs.extend(system.split(':').filter(|s| !s.is_empty()).map(PathBuf::from));
    dirs.push(PathBuf::from("/var/lib/flatpak/exports/share"));
    if let Some(home) = dirs::data_dir() {
        dirs.push(home.join("flatpak/exports/share"));
    }
    dirs
}

/// Application directories in discovery order, including roots that do not
/// exist yet so a page-owned watcher can notice a later installation.
pub fn application_dirs() -> Vec<PathBuf> {
    data_dirs().into_iter().map(|root| root.join("applications")).collect()
}

/// Parses the `[Desktop Entry]` group of a `.desktop` file.
pub fn parse_desktop_entry(text: &str) -> Option<HashMap<String, String>> {
    let mut in_entry = false;
    let mut map = HashMap::new();
    for line in text.lines() {
        let line = line.trim();
        if line.starts_with('[') {
            in_entry = line == "[Desktop Entry]";
            continue;
        }
        if !in_entry || line.starts_with('#') {
            continue;
        }
        if let Some((k, v)) = line.split_once('=') {
            map.entry(k.trim().to_string()).or_insert_with(|| v.trim().to_string());
        }
    }
    (!map.is_empty()).then_some(map)
}

/// Removes `%f %U …` field codes from an `Exec` line.
pub fn strip_field_codes(exec: &str) -> String {
    let mut out = Vec::new();
    for word in exec.split_whitespace() {
        if word.len() == 2 && word.starts_with('%') {
            continue;
        }
        out.push(word.replace("%%", "%"));
    }
    out.join(" ")
}

/// `key[lang]` (e.g. `Name[ar]`) when the entry translates it, else `key`.
fn localized<'a>(map: &'a HashMap<String, String>, key: &str, lang: &str) -> Option<&'a String> {
    map.get(&format!("{key}[{lang}]")).or_else(|| map.get(key))
}

/// Finds a full-color icon file by name in the user's icon theme chain.
pub fn find_icon(name: &str) -> Option<PathBuf> {
    crate::icon_theme::resolve(name, None, false).map(|r| r.path)
}

/// Scans every applications directory. Later directories never override an
/// earlier (user) entry with the same id.
pub fn discover() -> Vec<App> { discover_for(mandara_i18n::language()) }

/// Scan with one captured language. Background readers must not mix entry
/// languages when the interface switches locale during discovery.
pub fn discover_for(language: mandara_i18n::Lang) -> Vec<App> {
    discover_in_for(&data_dirs(), language, None)
}

/// Prepare a fresh catalog on a blocking worker, using one explicit theme
/// (or the current desktop preference). This also invalidates icon misses
/// left by an application/theme installation; ordinary discovery keeps its caches.
pub fn discover_for_theme(language: mandara_i18n::Lang, theme: Option<&str>) -> Vec<App> {
    crate::icon_theme::refresh_files();
    let theme = discovery_theme(theme, crate::icon_theme::desktop_icon_theme);
    discover_in_for(&data_dirs(), language, Some(&theme))
}

/// Empty configuration follows the desktop preference, matching the shell.
/// An explicit theme does not read fallback settings.
fn discovery_theme(theme: Option<&str>, desktop: impl FnOnce() -> Option<String>) -> String {
    theme.filter(|theme| !theme.is_empty()).map(str::to_owned).or_else(desktop).unwrap_or_else(|| "hicolor".into())
}

#[cfg(test)]
fn discover_in(roots: &[PathBuf]) -> Vec<App> {
    discover_in_for(roots, mandara_i18n::language(), None)
}

pub(crate) fn discover_in_for(roots: &[PathBuf], language: mandara_i18n::Lang, theme: Option<&str>) -> Vec<App> {
    let mut seen = std::collections::HashSet::new();
    let mut apps = Vec::new();
    for dir in roots {
        let Ok(entries) = std::fs::read_dir(dir.join("applications")) else { continue };
        let mut files: Vec<_> = entries.flatten().map(|e| e.path()).filter(|p| p.extension().is_some_and(|e| e == "desktop")).collect();
        files.sort();
        for path in files {
            let id = path.file_stem().and_then(|s| s.to_str()).unwrap_or_default().to_string();
            if !seen.insert(id.clone()) {
                continue;
            }
            let Ok(text) = std::fs::read_to_string(&path) else { continue };
            let Some(map) = parse_desktop_entry(&text) else { continue };
            let flag = |k: &str| map.get(k).is_some_and(|v| v == "true");
            if map.get("Type").is_some_and(|t| t != "Application") || flag("NoDisplay") || flag("Hidden") {
                continue;
            }
            let lang = language.code();
            let (Some(name), Some(exec)) = (localized(&map, "Name", lang), map.get("Exec")) else { continue };
            let exec = mandara_config::apps::unescaped(exec);
            // English keywords stay searchable next to the translated ones.
            let keywords = [map.get("Keywords"), map.get(&format!("Keywords[{lang}]"))].into_iter().flatten().cloned().collect::<Vec<_>>().join(";");
            apps.push(App {
                id,
                name: name.clone(),
                comment: localized(&map, "Comment", lang).or_else(|| localized(&map, "GenericName", lang)).cloned().unwrap_or_default(),
                origin: AppOrigin::of(&path, &exec),
                exec,
                icon: map.get("Icon").and_then(|icon| crate::icon_theme::resolve(icon, theme, false).map(|icon| icon.path)),
                keywords: keywords.replace(';', " "),
                terminal: flag("Terminal"),
                wm_class: map.get("StartupWMClass").filter(|c| !c.is_empty()).cloned(),
                actions: parse_desktop_actions(&text, lang),
                categories: map.get("Categories").cloned().unwrap_or_default(),
                synonyms: Box::default(),
            });
        }
    }
    apps.sort_by_key(|a| a.name.to_lowercase());
    apps
}

/// Studio → Applications' app-id aliases (`steam_app_*` → `steam`).
static ALIASES: std::sync::RwLock<Vec<mandara_config::apps::AppIdAlias>> = std::sync::RwLock::new(Vec::new());

/// Replaces the app-id aliases (kept in step with `apps.id_map`).
pub fn set_app_id_aliases(list: Vec<mandara_config::apps::AppIdAlias>) {
    if let Ok(mut a) = ALIASES.write() {
        *a = list;
    }
}

/// `app_id`, or the desktop id an alias maps it to.
pub(crate) fn aliased(app_id: &str) -> std::borrow::Cow<'_, str> {
    match ALIASES.read().ok().and_then(|a| mandara_config::apps::alias_for(&a, app_id).map(str::to_string)) {
        Some(d) => std::borrow::Cow::Owned(d),
        None => std::borrow::Cow::Borrowed(app_id),
    }
}

/// Resolves a window's app id (Wayland `app_id` / X11 class) to an icon in
/// the user's icon theme: via desktop entries (exact id, `StartupWMClass`,
/// id tail), then the app id itself. With `prefer_symbolic`, monochrome
/// `-symbolic` SVGs win (they tint with the palette).
pub fn icon_for_app_id(app_id: &str, prefer_symbolic: bool) -> Option<crate::icon_theme::ResolvedIcon> {
    if app_id.is_empty() {
        return None;
    }
    icon_from_index(&entry_index(), &aliased(app_id), None, prefer_symbolic)
}

/// The icon `name` stands for, else that of the first of `app_ids` with one.
/// One installed under any of them wins over one Mandara carries.
pub fn icon_for_name_or_app<'a>(name: &str, app_ids: impl IntoIterator<Item = &'a str>) -> Option<crate::icon_theme::ResolvedIcon> {
    let mut carried = None;
    let named = std::iter::once_with(|| crate::icon_theme::resolve(name, None, false));
    named.chain(app_ids.into_iter().map(|id| icon_for_app_id(id, false))).flatten().find_map(|icon| {
        if icon.carried() {
            carried.get_or_insert(icon);
            return None;
        }
        Some(icon)
    })
    .or(carried)
}

pub(crate) fn icon_from_index(index: &EntryIndex, app_id: &str, theme: Option<&str>, prefer_symbolic: bool) -> Option<crate::icon_theme::ResolvedIcon> {
    let key = app_id.to_lowercase();
    // Reverse-DNS ids (`org.mandara.studio`) only match exactly: their last
    // segment ("studio") would match unrelated apps (`com.obsproject.Studio`).
    let last = (!key.contains('.')).then(|| key.clone());
    let icons = &index.icons;
    let names: Vec<String> = [icons.get(&key).cloned(), last.as_ref().and_then(|l| icons.get(l).cloned()), Some(app_id.to_string()), Some(key.clone())]
        .into_iter()
        .flatten()
        .collect();
    // An icon installed under any of the names wins over one Mandara carries.
    let found = |carried: bool| names.iter().find_map(|n| crate::icon_theme::resolve(n, theme, prefer_symbolic).filter(|icon| icon.carried() == carried));
    found(false).or_else(|| found(true)).or_else(|| own_icon(&key))
}

/// Mandara's own windows show its logo, also where its icon file isn't
/// installed (a build run from its folder).
fn own_icon(app_id: &str) -> Option<crate::icon_theme::ResolvedIcon> {
    [mandara_core::STUDIO_APP_ID, mandara_core::SHELL_APP_ID].contains(&app_id).then(|| crate::icon_theme::ResolvedIcon { path: crate::launcher_art::PHOENIX_PATH.into(), symbolic: false })
}

/// The real name of a window's app from its desktop entry (matched like
/// [`icon_for_app_id`]), e.g. `chrome-<id>-Default` → `WhatsApp Web`.
pub fn name_for_app_id(app_id: &str) -> Option<String> {
    if app_id.is_empty() {
        return None;
    }
    let app_id = &*aliased(app_id);
    shell_app_name(app_id).or_else(|| entry_index().names.get(&app_id.to_lowercase()).cloned())
}

pub(crate) fn name_from_index(index: &EntryIndex, app_id: &str) -> Option<String> {
    shell_app_name(app_id).or_else(|| index.names.get(&app_id.to_lowercase()).cloned())
}

fn shell_app_name(app_id: &str) -> Option<String> {
    match app_id {
        mandara_core::STUDIO_APP_ID => Some(mandara_i18n::t("Mandara Studio").to_string()),
        mandara_core::SHELL_APP_ID => Some(mandara_i18n::t("Mandara").to_string()),
        _ => None,
    }
}

/// Desktop entries keyed by lowercase desktop id, `StartupWMClass` and id
/// tail: icon names and display names.
pub(crate) struct EntryIndex {
    icons: HashMap<String, String>,
    names: HashMap<String, String>,
}

static ENTRY_INDEX: std::sync::OnceLock<std::sync::RwLock<Option<std::sync::Arc<EntryIndex>>>> = std::sync::OnceLock::new();

fn entry_index() -> std::sync::Arc<EntryIndex> {
    let cache = ENTRY_INDEX.get_or_init(Default::default);
    if let Some(index) = cache.read().unwrap_or_else(|e| e.into_inner()).as_ref() { return index.clone(); }
    let mut cache = cache.write().unwrap_or_else(|e| e.into_inner());
    cache.get_or_insert_with(|| std::sync::Arc::new(build_entry_index())).clone()
}

fn refresh_entry_index() {
    if let Some(cache) = ENTRY_INDEX.get() { *cache.write().unwrap_or_else(|e| e.into_inner()) = None; }
}

pub(crate) fn build_entry_index() -> EntryIndex { entry_index_in(&data_dirs(), mandara_i18n::language()) }

/// An entry's own id comes before another entry's `StartupWMClass`, and that
/// before the last part of an id. Among several entries with the same class
/// or last part, those shown in menus come first, then the order of their
/// names, which is the order [`discover_in_for`] lists them in.
fn entry_index_in(roots: &[PathBuf], language: mandara_i18n::Lang) -> EntryIndex {
    struct Entry { id: String, class: Option<String>, icon: Option<String>, name: Option<String>, hidden: bool }
    let mut entries: Vec<Entry> = Vec::new();
    let mut seen = std::collections::HashSet::new();
    for dir in roots {
        let Ok(files) = std::fs::read_dir(dir.join("applications")) else { continue };
        let mut files: Vec<_> = files.flatten().map(|e| e.path()).filter(|p| p.extension().is_some_and(|e| e == "desktop")).collect();
        files.sort();
        for path in files {
            let Ok(text) = std::fs::read_to_string(&path) else { continue };
            let Some(mut map) = parse_desktop_entry(&text) else { continue };
            let id = path.file_stem().and_then(|s| s.to_str()).unwrap_or_default().to_lowercase();
            // The first directory's entry replaces the others of its id.
            if !seen.insert(id.clone()) { continue; }
            let hidden = ["NoDisplay", "Hidden"].iter().any(|flag| map.get(*flag).is_some_and(|v| v == "true"));
            let name = localized(&map, "Name", language.code()).filter(|name| !name.is_empty()).cloned();
            let mut field = |name: &str| map.remove(name).filter(|v| !v.is_empty());
            entries.push(Entry { id, class: field("StartupWMClass").map(|c| c.to_lowercase()), icon: field("Icon"), name, hidden });
        }
    }
    drop(seen);
    entries.sort_by_cached_key(|e| (e.hidden, e.name.as_deref().unwrap_or_default().to_lowercase()));
    let (mut icons, mut names) = (HashMap::new(), HashMap::new());
    let keys: [fn(&Entry) -> Option<&str>; 3] = [|e| Some(&e.id), |e| e.class.as_deref(), |e| e.id.rsplit('.').next()];
    for key in keys {
        for entry in &entries {
            let Some(key) = key(entry) else { continue };
            for (value, index) in [(&entry.icon, &mut icons), (&entry.name, &mut names)] {
                if let Some(value) = value && !index.contains_key(key) {
                    index.insert(key.to_string(), value.clone());
                }
            }
        }
    }
    EntryIndex { icons, names }
}

pub use mandara_config::apps::{command_words, exec_words as parse_exec};

/// Terminals tried, in order, for `Terminal=true` apps when neither the
/// launcher setting nor `$TERMINAL` names one: `(program, flag that runs
/// a command)`.
const TERMINALS: &[(&str, &str)] = &[("ghostty", "-e"), ("kitty", "-e"), ("foot", "-e"), ("alacritty", "-e"), ("wezterm", "start --"), ("konsole", "-e"), ("gnome-terminal", "--"), ("xterm", "-e")];

/// Whether `program` is an executable on `$PATH` (or an existing path).
pub fn on_path(program: &str) -> bool {
    if program.contains('/') {
        return std::path::Path::new(program).exists();
    }
    std::env::var_os("PATH").is_some_and(|path| std::env::split_paths(&path).any(|d| d.join(program).is_file()))
}

/// The argv prefix that runs a command in a terminal: the configured
/// command (`ghostty -e`), else `$TERMINAL -e`, else the first installed
/// well-known terminal.
pub fn terminal_prefix(configured: &str) -> Vec<String> {
    let configured = configured.trim();
    if !configured.is_empty() {
        let words = command_words(configured);
        // A bare program name gets its own "run this" flag (`wezterm start
        // --`, `gnome-terminal --`), else the usual `-e`.
        return if words.len() == 1 { with_run_flag(&words[0]) } else { words };
    }
    if let Ok(term) = std::env::var("TERMINAL")
        && command_words(&term).first().is_some_and(|program| !program.is_empty())
    {
        return named_prefix(&term);
    }
    let (program, flag) = TERMINALS.iter().find(|(p, _)| on_path(p)).copied().unwrap_or(TERMINALS[0]);
    std::iter::once(program.to_string()).chain(flag.split_whitespace().map(str::to_string)).collect()
}

/// [`terminal_prefix`] for a `$TERMINAL`, which may hold options
/// (`kitty --single-instance`) but no flag that runs a command.
fn named_prefix(terminal: &str) -> Vec<String> {
    let words = command_words(&mandara_config::apps::running_a_command(terminal.trim().to_string()));
    if words.len() == 1 { with_run_flag(&words[0]) } else { words }
}

/// `program` plus the flag that makes it run a command, from
/// [`TERMINALS`] by its file name, else `-e`.
fn with_run_flag(program: &str) -> Vec<String> {
    let base = std::path::Path::new(program).file_name().and_then(|n| n.to_str()).unwrap_or(program);
    let flag = TERMINALS.iter().find(|(p, _)| *p == base).map_or("-e", |(_, f)| f);
    std::iter::once(program.to_string()).chain(flag.split_whitespace().map(str::to_string)).collect()
}

/// The full argv for running `exec` under the launch options: terminal
/// for `Terminal=true` apps, then the wrapper (`uwsm app --`).
pub fn launch_argv(exec: &str, terminal: bool, options: &mandara_config::workflow::LaunchOptions) -> Vec<String> {
    let mut argv = parse_exec(exec);
    if terminal {
        argv.splice(0..0, terminal_prefix(&options.terminal));
    }
    let wrapper = parse_exec(options.wrapper.trim());
    argv.splice(0..0, wrapper);
    argv
}

/// Launches an app detached from the shell: argv is executed directly (no
/// shell) in its own process group.
pub fn launch(app: &App) -> Result<(), String> {
    launch_with(app, None, &mandara_config::workflow::LaunchOptions::default())
}

/// Launches an app (or one of its desktop actions) with the launch options:
/// wrapper, terminal, and optionally its own systemd scope.
pub fn launch_with(app: &App, action: Option<&DesktopAction>, options: &mandara_config::workflow::LaunchOptions) -> Result<(), String> {
    use std::os::unix::process::CommandExt as _;
    let exec = action.map_or(app.exec.as_str(), |a| a.exec.as_str());
    let argv = launch_argv(exec, app.terminal, options);
    let (program, args) = argv.split_first().ok_or_else(|| format!("{} has an empty Exec line", app.name))?;
    let mut command = Command::new(program);
    command.args(args).stdin(Stdio::null()).stdout(Stdio::null()).stderr(Stdio::null());
    let shared = launched_apps_procs();
    // A new session, so the app doesn't receive the hang-up sent when the
    // shell's session ends. setsid also puts it in a process group of its own.
    // The app also joins the cgroup for launched apps before it runs, outside
    // the unit that runs Mandara, so everything it starts inherits that
    // cgroup and stopping a systemd service that runs Mandara
    // (KillMode=mixed) leaves the app running.
    // SAFETY: setsid, open, write and close are async-signal-safe, and the
    // closure allocates nothing.
    unsafe {
        command.pre_exec(move || {
            if libc::setsid() == -1 {
                return Err(std::io::Error::last_os_error());
            }
            if let Some(path) = shared {
                let fd = libc::open(path.as_ptr(), libc::O_WRONLY | libc::O_CLOEXEC);
                if fd != -1 {
                    // "0" moves the writing process itself.
                    libc::write(fd, c"0".as_ptr().cast(), 1);
                    libc::close(fd);
                }
            }
            Ok(())
        });
    }
    let child = command.spawn().map_err(|e| format!("launching {}: {e}", app.name))?;
    let pid = child.id();
    // Waited for in the background, so it never lingers as a zombie.
    mandara_services::reaper::adopt(child);
    #[cfg(target_os = "linux")]
    if shared.is_some() {
        let cgroup = std::fs::read_to_string(format!("/proc/{pid}/cgroup")).unwrap_or_default();
        if !cgroup.trim().ends_with(&format!("/app.slice/{LAUNCHED_APPS_CGROUP}")) && std::path::Path::new(&format!("/proc/{pid}")).exists() {
            tracing::warn!("{} couldn't join the {LAUNCHED_APPS_CGROUP} cgroup and stays in {}", app.name, cgroup.trim());
        }
    }
    let name = app.name.clone();
    if options.systemd_scope {
        let id = app.id.clone();
        // A D-Bus round trip: off the UI thread.
        std::thread::spawn(move || {
            if let Err(err) = mandara_services::app_scope::move_into_scope(&id, pid, &name) {
                tracing::warn!("systemd scope for {name}: {err}");
            }
        });
    }
    Ok(())
}

/// Name of the cgroup under the user manager's `app.slice` that launched
/// apps join before they run.
#[cfg(target_os = "linux")]
const LAUNCHED_APPS_CGROUP: &str = "mandara-launched";

/// `cgroup.procs` of [`LAUNCHED_APPS_CGROUP`], creating that cgroup if it
/// doesn't exist yet. `None` where the user manager's `app.slice` isn't
/// available, such as without systemd.
#[cfg(target_os = "linux")]
fn launched_apps_procs() -> Option<&'static std::ffi::CString> {
    static PATH: std::sync::OnceLock<Option<(std::path::PathBuf, std::ffi::CString)>> = std::sync::OnceLock::new();
    let (dir, procs) = PATH
        .get_or_init(|| {
            // SAFETY: getuid has no preconditions.
            let uid = unsafe { libc::getuid() };
            let dir = std::path::PathBuf::from(format!("/sys/fs/cgroup/user.slice/user-{uid}.slice/user@{uid}.service/app.slice/{LAUNCHED_APPS_CGROUP}"));
            let procs = std::ffi::CString::new(dir.join("cgroup.procs").as_os_str().as_encoded_bytes()).ok()?;
            Some((dir, procs))
        })
        .as_ref()?;
    if !dir.is_dir() && std::fs::create_dir(dir).is_err() && !dir.is_dir() {
        return None;
    }
    Some(procs)
}

#[cfg(not(target_os = "linux"))]
fn launched_apps_procs() -> Option<&'static std::ffi::CString> {
    None
}

/// Evaluates arithmetic: `+ - * / ^` (also `x`, `×`, `÷`, `**`), `%` as
/// modulo between numbers and as percent after one (`50%` = 0.5,
/// `200 * 15%` = 30), `!` factorial, parentheses, unary minus below `^`
/// (`-2^2` = -4), scientific notation (`1.5e3`), the constants `pi`, `e`,
/// `tau` and the functions `sqrt cbrt abs ln log log2 log10 exp sin cos tan
/// asin acos atan floor ceil round` (radians).
pub fn calculate(expr: &str) -> Option<f64> {
    struct P<'a> {
        s: &'a [u8],
        i: usize,
    }
    impl P<'_> {
        fn ws(&mut self) {
            while self.i < self.s.len() && self.s[self.i].is_ascii_whitespace() {
                self.i += 1;
            }
        }
        fn peek(&mut self) -> Option<u8> {
            self.ws();
            self.s.get(self.i).copied()
        }
        /// The first non-space byte after the current one.
        fn peek_after(&self) -> Option<u8> {
            self.s[self.i + 1..].iter().copied().find(|b| !b.is_ascii_whitespace())
        }
        fn expr(&mut self) -> Option<f64> {
            let mut v = self.term()?;
            while let Some(c @ (b'+' | b'-')) = self.peek() {
                self.i += 1;
                let r = self.term()?;
                v = if c == b'+' { v + r } else { v - r };
            }
            Some(v)
        }
        fn term(&mut self) -> Option<f64> {
            let mut v = self.unary()?;
            while let Some(c @ (b'*' | b'/' | b'%' | b'x')) = self.peek() {
                self.i += 1;
                let r = self.unary()?;
                v = match c {
                    b'/' => v / r,
                    b'%' => v % r,
                    _ => v * r,
                };
            }
            Some(v)
        }
        fn unary(&mut self) -> Option<f64> {
            match self.peek() {
                Some(b'-') => {
                    self.i += 1;
                    Some(-self.unary()?)
                }
                Some(b'+') => {
                    self.i += 1;
                    self.unary()
                }
                _ => self.power(),
            }
        }
        /// Right-associative; the exponent may be signed (`2^-1`).
        fn power(&mut self) -> Option<f64> {
            let base = self.postfix()?;
            if self.peek() == Some(b'^') {
                self.i += 1;
                return Some(base.powf(self.unary()?));
            }
            Some(base)
        }
        fn postfix(&mut self) -> Option<f64> {
            let mut v = self.atom()?;
            loop {
                match self.peek() {
                    // `%` followed by an operand is modulo (handled by `term`).
                    Some(b'%') if !self.peek_after().is_some_and(|b| b.is_ascii_alphanumeric() || b == b'.' || b == b'(') => {
                        self.i += 1;
                        v /= 100.0;
                    }
                    Some(b'!') => {
                        self.i += 1;
                        if v < 0.0 || v.fract() != 0.0 || v > 170.0 {
                            return None;
                        }
                        v = (1..=v as u32).map(f64::from).product();
                    }
                    _ => return Some(v),
                }
            }
        }
        fn atom(&mut self) -> Option<f64> {
            match self.peek()? {
                b'(' => {
                    self.i += 1;
                    let v = self.expr()?;
                    if self.peek() != Some(b')') {
                        return None;
                    }
                    self.i += 1;
                    Some(v)
                }
                b'0'..=b'9' | b'.' => {
                    let start = self.i;
                    while self.i < self.s.len() && (self.s[self.i].is_ascii_digit() || self.s[self.i] == b'.') {
                        self.i += 1;
                    }
                    // Exponent: `1e3`, `2.5E-4` (a bare `e` is the constant).
                    if matches!(self.s.get(self.i), Some(b'e' | b'E')) {
                        let mut j = self.i + 1;
                        if matches!(self.s.get(j), Some(b'+' | b'-')) {
                            j += 1;
                        }
                        if self.s.get(j).is_some_and(u8::is_ascii_digit) {
                            self.i = j;
                            while self.i < self.s.len() && self.s[self.i].is_ascii_digit() {
                                self.i += 1;
                            }
                        }
                    }
                    std::str::from_utf8(&self.s[start..self.i]).ok()?.parse().ok()
                }
                b'a'..=b'z' | b'A'..=b'Z' => {
                    let start = self.i;
                    while self.i < self.s.len() && self.s[self.i].is_ascii_alphanumeric() {
                        self.i += 1;
                    }
                    let name = std::str::from_utf8(&self.s[start..self.i]).ok()?.to_ascii_lowercase();
                    match name.as_str() {
                        "pi" => return Some(std::f64::consts::PI),
                        "e" => return Some(std::f64::consts::E),
                        "tau" => return Some(std::f64::consts::TAU),
                        _ => {}
                    }
                    let f: fn(f64) -> f64 = match name.as_str() {
                        "sqrt" => f64::sqrt,
                        "cbrt" => f64::cbrt,
                        "abs" => f64::abs,
                        "ln" => f64::ln,
                        "log" | "log10" => f64::log10,
                        "log2" => f64::log2,
                        "exp" => f64::exp,
                        "sin" => f64::sin,
                        "cos" => f64::cos,
                        "tan" => f64::tan,
                        "asin" => f64::asin,
                        "acos" => f64::acos,
                        "atan" => f64::atan,
                        "floor" => f64::floor,
                        "ceil" => f64::ceil,
                        "round" => f64::round,
                        _ => return None,
                    };
                    // `sqrt(16)^2` applies to the parenthesis; `sqrt 16` to the operand.
                    let arg = if self.peek() == Some(b'(') { self.atom()? } else { self.unary()? };
                    Some(f(arg))
                }
                _ => None,
            }
        }
    }
    let normalized = expr.replace('×', "*").replace('÷', "/").replace('−', "-").replace("**", "^").replace('π', "pi");
    let mut p = P { s: normalized.as_bytes(), i: 0 };
    let v = p.expr()?;
    (p.peek().is_none() && v.is_finite()).then_some(v)
}

#[cfg(test)]
mod tests {
    use super::*;

    /// An app's own entry names its windows, whoever else claims its class,
    /// and equals are always settled the same way.
    #[test]
    fn a_window_belongs_to_the_entry_of_its_id_first() {
        let root = tempfile::tempdir().unwrap();
        let (user, system) = (root.path().join("user"), root.path().join("system"));
        let entry = |dir: &PathBuf, id: &str, name: &str, more: &str| {
            std::fs::create_dir_all(dir.join("applications")).unwrap();
            std::fs::write(dir.join(format!("applications/{id}.desktop")), format!("[Desktop Entry]\nType=Application\nName={name}\nExec=x\nIcon={id}-icon\n{more}\n")).unwrap();
        };
        entry(&user, "web-private", "Web (private)", "StartupWMClass=Web");
        entry(&system, "web", "Web", "StartupWMClass=web");
        entry(&user, "mail-b", "Mail B", "StartupWMClass=mail-client");
        entry(&system, "mail-a", "Mail A", "StartupWMClass=mail-client");
        entry(&user, "aaa", "Aaa", "StartupWMClass=mail-client\nNoDisplay=true");
        entry(&system, "org.example.Notes", "Notes", "");
        entry(&user, "org.example.Maps", "My maps", "");
        entry(&system, "org.example.Maps", "Maps", "StartupWMClass=replaced");
        let roots = [user, system];
        let index = entry_index_in(&roots, mandara_i18n::Lang::En);
        let apps = discover_in_for(&roots, mandara_i18n::Lang::En, None);
        for (app_id, name, icon) in [
            ("web", "Web", "web-icon"),
            ("web-private", "Web (private)", "web-private-icon"),
            ("Mail-Client", "Mail A", "mail-a-icon"),
            ("notes", "Notes", "org.example.Notes-icon"),
            ("org.example.maps", "My maps", "org.example.Maps-icon"),
        ] {
            assert_eq!(name_from_index(&index, app_id).as_deref(), Some(name), "{app_id}");
            assert_eq!(index.icons.get(&app_id.to_lowercase()).map(String::as_str), Some(icon), "{app_id}");
            assert_eq!(crate::windows::desktop_entry_for(app_id, &apps).map(|a| a.name.as_str()), Some(name), "{app_id}: the dock agrees");
        }
        assert_eq!(name_from_index(&index, "replaced"), None, "a replaced entry has no say");
        // Names are the language's own here too, and so is their order.
        entry(&roots[1], "mail-b", "Mail B", "");
        entry(&roots[0], "mail-b", "Mail B\nName[de]=Aktuelle Post", "StartupWMClass=mail-client");
        let (index, apps) = (entry_index_in(&roots, mandara_i18n::Lang::De), discover_in_for(&roots, mandara_i18n::Lang::De, None));
        assert_eq!(name_from_index(&index, "mail-client").as_deref(), Some("Aktuelle Post"));
        assert_eq!(crate::windows::desktop_entry_for("mail-client", &apps).map(|a| a.name.as_str()), Some("Aktuelle Post"));
    }

    /// Studio → Applications' terminal runs `Terminal=true` apps with the
    /// right flag for that terminal.
    #[test]
    fn mandaras_own_windows_never_lack_an_icon() {
        let empty = EntryIndex { icons: HashMap::new(), names: HashMap::new() };
        for id in [mandara_core::STUDIO_APP_ID, mandara_core::SHELL_APP_ID] {
            let icon = icon_from_index(&empty, id, Some("no-such-theme"), false).unwrap();
            assert!(!icon.symbolic, "{id}");
            // Its file, or the logo inside the program.
            assert!(icon.path.is_file() || crate::launcher_art::asset(&icon.path).is_some(), "{id}: {}", icon.path.display());
        }
        assert!(own_icon("com.example.Studio").is_none());
    }

    #[test]
    fn an_installed_icon_wins_over_a_carried_one_named_first() {
        let dir = tempfile::tempdir().unwrap();
        let file = dir.path().join("installed.png");
        std::fs::write(&file, b"png").unwrap();
        // The entry's icon name comes first, and only Mandara has that one.
        let id = file.to_string_lossy().to_lowercase();
        let index = EntryIndex { icons: HashMap::from([(id, crate::launcher_art::CON.id.to_string())]), names: HashMap::new() };
        let icon = icon_from_index(&index, &file.to_string_lossy(), Some("no-such-theme"), false).unwrap();
        assert!(!icon.carried(), "{}", icon.path.display());
    }

    #[test]
    fn a_name_only_mandara_has_an_icon_for_leaves_room_for_the_apps_own() {
        let dir = tempfile::tempdir().unwrap();
        let file = dir.path().join("installed.png");
        std::fs::write(&file, b"png").unwrap();
        let (con, file) = (crate::launcher_art::CON.id, file.to_string_lossy().into_owned());
        // An absolute path resolves as itself, like an entry's `Icon=/…`.
        assert_eq!(icon_for_name_or_app(con, [file.as_str()]).unwrap().path, PathBuf::from(&file));
        assert_eq!(icon_for_name_or_app(&file, [con]).unwrap().path, PathBuf::from(&file));
        assert!(icon_for_name_or_app(con, []).is_some());
        assert!(icon_for_name_or_app("", []).is_none());
    }

    #[test]
    fn configured_terminals_get_their_run_flag() {
        assert_eq!(terminal_prefix("wezterm"), ["wezterm", "start", "--"]);
        assert_eq!(terminal_prefix("/usr/bin/gnome-terminal"), ["/usr/bin/gnome-terminal", "--"]);
        assert_eq!(terminal_prefix("ghostty"), ["ghostty", "-e"]);
        assert_eq!(terminal_prefix("myterm"), ["myterm", "-e"], "unknown: -e");
        assert_eq!(terminal_prefix("kitty --single-instance -e"), ["kitty", "--single-instance", "-e"], "a full command is used as written");
        // `$TERMINAL` may hold options too.
        assert_eq!(named_prefix("foot --app-id 'x'"), ["foot", "--app-id", "'x'", "-e"]);
        assert_eq!(named_prefix(r#""/a b/kitty" --single-instance"#), ["/a b/kitty", "--single-instance", "-e"]);
        assert_eq!(named_prefix("wezterm --config-file /a.lua"), ["wezterm", "--config-file", "/a.lua", "start", "--"]);
        assert_eq!(named_prefix("gnome-terminal"), ["gnome-terminal", "--"]);
        assert_eq!(named_prefix("xterm -e"), ["xterm", "-e"]);
        let opts = mandara_config::workflow::LaunchOptions { terminal: "wezterm".into(), ..Default::default() };
        assert_eq!(launch_argv("htop", true, &opts), ["wezterm", "start", "--", "htop"]);
    }

    #[test]
    fn localized_names_win_for_their_language() {
        let map = parse_desktop_entry("[Desktop Entry]\nName=Mandara Studio\nName[ar]=ستوديو المندرة\nComment=Settings\n").unwrap();
        assert_eq!(localized(&map, "Name", "ar").map(String::as_str), Some("ستوديو المندرة"));
        assert_eq!(localized(&map, "Name", "de").map(String::as_str), Some("Mandara Studio"));
        assert_eq!(localized(&map, "Comment", "ar").map(String::as_str), Some("Settings"));
    }

    #[test]
    fn synonyms_come_from_the_table_in_english_and_mandaras_language() {
        use mandara_i18n::Lang;
        let app = |id: &str| App { id: id.into(), name: id.into(), ..Default::default() };
        let mut apps = vec![app("org.skwir.skwir"), app("org.skwir.skwir.view"), app("org.gnome.Nautilus")];
        apply_synonyms(&mut apps, Lang::En);
        assert_eq!(&*apps[0].synonyms, "files;file manager;folders", "English is listed once");
        assert!(apps[1].synonyms.is_empty() && apps[2].synonyms.is_empty(), "only the main app, by exact id");
        assert!(apps[0].synonym_is("file manager") && !apps[0].synonym_is("file") && !apps[2].synonym_is(""));
        assert!(apps[0].haystack().ends_with(" files;file manager;folders"));
        assert_eq!(apps[2].haystack(), "org.gnome.Nautilus  org.gnome.Nautilus", "no words, no change");
        apply_synonyms(&mut apps, Lang::Ru);
        assert_eq!(&*apps[0].synonyms, "files;file manager;folders;файлы;файловый менеджер;папки");
        // Every row is unique and has words translated in every language.
        let mut ids: Vec<&str> = APP_SYNONYMS.iter().map(|(id, _)| *id).collect();
        ids.sort_unstable();
        ids.dedup();
        assert_eq!(ids.len(), APP_SYNONYMS.len());
        for (id, words) in APP_SYNONYMS {
            assert!(!words.is_empty() && !id.ends_with(".desktop"), "{id}");
            assert_eq!(synonyms_for(id), *words);
            for lang in Lang::ALL.into_iter().filter(|l| *l != Lang::En) {
                for word in *words {
                    assert!(mandara_i18n::lookup(lang, word).is_some_and(|t| !t.trim().is_empty() && !t.contains(';')), "{lang:?}: {word}");
                }
            }
        }
        assert!(synonyms_for("org.skwir.skwir.view").is_empty());
    }

    #[test]
    fn parses_desktop_entries() {
        let text = "[Desktop Entry]\nName=Zed\nExec=zed %U\nIcon=zed\nKeywords=editor;code;\n[Desktop Action new]\nName=New Window\n";
        let map = parse_desktop_entry(text).unwrap();
        assert_eq!(map["Name"], "Zed");
        assert_eq!(strip_field_codes(&map["Exec"]), "zed");
        assert_eq!(strip_field_codes("echo 100%% %f"), "echo 100%");
    }

    /// A path with `$` is escaped twice in an entry: as a desktop entry's
    /// value, then inside the quotes of its `Exec`.
    #[test]
    fn an_apps_command_is_decoded_as_its_entry_wrote_it() {
        let root = tempfile::tempdir().unwrap();
        std::fs::create_dir(root.path().join("applications")).unwrap();
        let text = "[Desktop Entry]\nType=Application\nName=Con\nExec=\"/a \\\\$b/con\" -x %U\nActions=new;\n[Desktop Action new]\nName=New\nExec=\"/a \\\\$b/con\" --new\n";
        std::fs::write(root.path().join("applications/con.desktop"), text).unwrap();
        let apps = discover_in(&[root.path().into()]);
        assert_eq!(parse_exec(&apps[0].exec), ["/a $b/con", "-x"]);
        assert_eq!(parse_exec(&apps[0].actions[0].exec), ["/a $b/con", "--new"]);
    }

    #[test]
    fn desktop_actions_follow_the_actions_key() {
        let text = "[Desktop Entry]\nName=Fox\nExec=fox %u\nActions=new-window;private;broken;\n[Desktop Action private]\nName=New Private Window\nExec=fox --private\n[Desktop Action new-window]\nName=New Window\nExec=fox --new\n[Desktop Action broken]\nName=Nope\n";
        let actions = parse_desktop_actions(text, "en");
        assert_eq!(actions.iter().map(|a| a.name.as_str()).collect::<Vec<_>>(), ["New Window", "New Private Window"]);
        assert_eq!(actions[1].exec, "fox --private");
        assert!(parse_desktop_actions("[Desktop Entry]\nName=x\n", "en").is_empty());
    }

    #[test]
    fn desktop_actions_are_named_in_mandaras_language() {
        let text = "[Desktop Entry]\nName=Fox\nName[ar]=ثعلب\nExec=fox\nActions=private;profiles;\n[Desktop Action private]\nName=New Private Window\nName[ar]=نافذة خاصة جديدة\nExec=fox --private\n[Desktop Action profiles]\nName=Open Profile Manager\nExec=fox -P\n";
        let names = |lang| parse_desktop_actions(text, lang).into_iter().map(|a| a.name).collect::<Vec<_>>();
        assert_eq!(names("ar"), ["نافذة خاصة جديدة", "Open Profile Manager"], "an untranslated one keeps its own name");
        assert_eq!(names("en"), ["New Private Window", "Open Profile Manager"]);
    }

    /// The pid of this process's child running `sleep <seconds>`, if it runs.
    #[cfg(target_os = "linux")]
    fn child_running_sleep(seconds: &str) -> Option<i32> {
        let me = std::process::id().to_string();
        std::fs::read_dir("/proc").ok()?.flatten().find_map(|entry| {
            let pid = entry.file_name().to_str()?.parse::<i32>().ok()?;
            let cmdline = std::fs::read(entry.path().join("cmdline")).ok()?;
            let args: Vec<_> = cmdline.split(|&b| b == 0).collect();
            let status = std::fs::read_to_string(entry.path().join("status")).ok()?;
            let child = status.lines().any(|line| line.strip_prefix("PPid:").is_some_and(|p| p.trim() == me));
            (child && args.first() == Some(&b"sleep".as_slice()) && args.get(1) == Some(&seconds.as_bytes())).then_some(pid)
        })
    }

    /// Quotes `arg` as one `Exec` argument for [`parse_exec`]: inside double
    /// quotes, `"`, `` ` ``, `$` and `\` are escaped with a backslash.
    #[cfg(target_os = "linux")]
    fn exec_argument(arg: &str) -> String {
        let mut quoted = String::from("\"");
        for c in arg.chars() {
            if matches!(c, '"' | '`' | '$' | '\\') {
                quoted.push('\\');
            }
            quoted.push(c);
        }
        quoted.push('"');
        quoted
    }

    /// The sandbox's session bus and the system bus address that reaches nothing.
    #[cfg(target_os = "linux")]
    const SANDBOX_SYSTEM_BUS: &str = "unix:path=/nonexistent";

    /// Whether `runtime` is this checkout's demo sandbox and the buses are
    /// the sandbox's own: its session bus, and a system bus that reaches
    /// nothing. A marker alone is not enough, because the real session bus
    /// would still carry `StartTransientUnit` to the real user manager.
    #[cfg(target_os = "linux")]
    fn isolated_session(runtime: &std::path::Path, marker: &str, session_bus: &str, system_bus: &str, sandbox: &std::path::Path) -> bool {
        std::path::Path::new(marker.trim()) == sandbox
            && session_bus == format!("unix:path={}", runtime.join("bus").display())
            && system_bus == SANDBOX_SYSTEM_BUS
    }

    /// Whether this test runs in this checkout's demo sandbox, with that
    /// sandbox's buses. Tests that launch apps or talk to systemd run only there.
    #[cfg(target_os = "linux")]
    fn in_sandbox() -> bool {
        let Some(runtime) = std::env::var_os("XDG_RUNTIME_DIR") else { return false };
        let runtime = std::path::Path::new(&runtime);
        let sandbox = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../../target/sandbox");
        let Ok(root) = sandbox.canonicalize() else { return false };
        let Ok(marker) = std::fs::read_to_string(runtime.join(".mandara-sandbox")) else { return false };
        let session = std::env::var("DBUS_SESSION_BUS_ADDRESS").unwrap_or_default();
        let system = std::env::var("DBUS_SYSTEM_BUS_ADDRESS").unwrap_or_default();
        isolated_session(runtime, &marker, &session, &system, &root)
    }

    #[cfg(target_os = "linux")]
    #[test]
    fn launch_tests_require_the_sandbox_buses() {
        let runtime = std::path::Path::new("/tmp/mandara-sandbox-1000");
        let sandbox = std::path::Path::new("/work/mandara/target/sandbox");
        let session = "unix:path=/tmp/mandara-sandbox-1000/bus";
        assert!(isolated_session(runtime, "/work/mandara/target/sandbox\n", session, SANDBOX_SYSTEM_BUS, sandbox));
        assert!(!isolated_session(runtime, "another desktop", session, SANDBOX_SYSTEM_BUS, sandbox));
        assert!(!isolated_session(runtime, "/work/mandara/target/sandbox", "unix:path=/run/user/1000/bus", SANDBOX_SYSTEM_BUS, sandbox));
        assert!(!isolated_session(runtime, "/work/mandara/target/sandbox", session, "unix:path=/run/dbus/system_bus_socket", sandbox));
    }

    #[cfg(target_os = "linux")]
    #[test]
    fn exec_arguments_keep_paths_with_spaces_and_quotes_whole() {
        for arg in ["/work/Mandara Shell/target/debug/deps/mandara_ui-1", "MANDARA_TEST_FORK_FILE=/tmp/a \"b\" $c\\d", "plain"] {
            assert_eq!(parse_exec(&exec_argument(arg)), [arg]);
        }
    }

    /// Stands in for an app that forks as soon as it starts: it starts
    /// `sleep` at once and writes both pids to the file named by
    /// `MANDARA_TEST_FORK_FILE`.
    #[cfg(target_os = "linux")]
    #[test]
    #[ignore = "run as a launched app by launched_apps_and_what_they_fork_survive_stopping_the_service"]
    fn forking_app_helper() {
        let Ok(file) = std::env::var("MANDARA_TEST_FORK_FILE") else { return };
        let mut child = Command::new("sleep").arg("33.417").spawn().unwrap();
        std::fs::write(&file, format!("{} {}", std::process::id(), child.id())).unwrap();
        let _ = child.wait();
    }

    /// Stands in for Mandara running as a service: launches the forking app
    /// and keeps running until it is stopped.
    #[cfg(target_os = "linux")]
    #[test]
    #[ignore = "run inside a transient service by launched_apps_and_what_they_fork_survive_stopping_the_service"]
    fn launching_service_helper() {
        let Ok(file) = std::env::var("MANDARA_TEST_FORK_FILE") else { return };
        let exe = std::env::current_exe().unwrap();
        let app = App {
            id: "mandara-fork-test".into(),
            name: "Fork test".into(),
            exec: format!(
                "env {} {} --exact apps::tests::forking_app_helper --ignored",
                exec_argument(&format!("MANDARA_TEST_FORK_FILE={file}")),
                exec_argument(&exe.display().to_string())
            ),
            ..Default::default()
        };
        launch_with(&app, None, &mandara_config::workflow::LaunchOptions::default()).unwrap();
        std::thread::sleep(std::time::Duration::from_secs(60));
    }

    /// Issue #427: an app launched from a systemd service that runs Mandara,
    /// and a process that app forks right away, keep running after the
    /// service is stopped with `KillMode=mixed`.
    #[cfg(target_os = "linux")]
    #[test]
    fn launched_apps_and_what_they_fork_survive_stopping_the_service() {
        let runtime = std::env::var("XDG_RUNTIME_DIR").unwrap_or_default();
        // The user manager's socket has to live in the sandbox runtime.
        // The demo sandbox does not run one, so this stays skipped rather
        // than starting a unit on the logged-in user manager.
        if !in_sandbox() || !std::path::Path::new(&runtime).join("systemd/private").exists() || launched_apps_procs().is_none() {
            return;
        }
        let dir = tempfile::tempdir().unwrap();
        let file = dir.path().join("pids");
        let unit = format!("mandara-launch-test-{}.service", std::process::id());
        let exe = std::env::current_exe().unwrap();
        let started = Command::new("systemd-run")
            .args(["--user", "--collect", "--quiet", "--property=KillMode=mixed", &format!("--unit={unit}")])
            .arg(format!("--setenv=MANDARA_TEST_FORK_FILE={}", file.display()))
            .arg(&exe)
            .args(["--exact", "apps::tests::launching_service_helper", "--ignored"])
            .status()
            .is_ok_and(|s| s.success());
        assert!(started, "the transient service started");
        let deadline = std::time::Instant::now() + std::time::Duration::from_secs(10);
        let pids = loop {
            if let Ok(text) = std::fs::read_to_string(&file) {
                let pids: Vec<i32> = text.split_whitespace().filter_map(|p| p.parse().ok()).collect();
                if pids.len() == 2 {
                    break pids;
                }
            }
            if std::time::Instant::now() >= deadline {
                break Vec::new();
            }
            std::thread::sleep(std::time::Duration::from_millis(20));
        };
        let cgroups: Vec<String> = pids.iter().map(|pid| std::fs::read_to_string(format!("/proc/{pid}/cgroup")).unwrap_or_default()).collect();
        let stopped = Command::new("systemctl").args(["--user", "stop", &unit]).status().is_ok_and(|s| s.success());
        std::thread::sleep(std::time::Duration::from_millis(300));
        let service_active = Command::new("systemctl").args(["--user", "is-active", "--quiet", &unit]).status().is_ok_and(|s| s.success());
        let alive: Vec<bool> = pids.iter().map(|pid| std::path::Path::new(&format!("/proc/{pid}")).exists() && !std::fs::read_to_string(format!("/proc/{pid}/stat")).is_ok_and(|s| s.rsplit(')').next().is_some_and(|rest| rest.trim_start().starts_with('Z')))).collect();
        for &pid in &pids {
            // SAFETY: the pids are processes this test started.
            unsafe {
                libc::kill(pid, libc::SIGKILL);
            }
        }
        assert!(stopped && !service_active, "the transient service was stopped");
        assert_eq!(pids.len(), 2, "the forking app started and forked");
        for cgroup in &cgroups {
            assert!(cgroup.trim().ends_with(&format!("/app.slice/{LAUNCHED_APPS_CGROUP}")), "in {LAUNCHED_APPS_CGROUP}: {cgroup}");
        }
        assert!(alive.iter().all(|&a| a), "the app and the process it forked survive stopping the service: {alive:?}");
    }

    /// Issue #427: an app started from the launcher gets a session of its
    /// own and joins the cgroup for launched apps before it runs, so ending
    /// the shell's session or stopping its service doesn't end the app.
    #[cfg(target_os = "linux")]
    #[test]
    fn launched_apps_start_in_their_own_session_and_cgroup() {
        if !in_sandbox() {
            return;
        }
        // Durations no other test launches.
        let launches = [("31.417", false), ("32.417", true)];
        let mut pids = Vec::new();
        for (seconds, scope) in launches {
            let app = App { id: "mandara-session-test".into(), name: "Session test".into(), exec: format!("sleep {seconds}"), ..Default::default() };
            let options = mandara_config::workflow::LaunchOptions { systemd_scope: scope, ..Default::default() };
            launch_with(&app, None, &options).unwrap();
            let deadline = std::time::Instant::now() + std::time::Duration::from_secs(5);
            let pid = loop {
                if let Some(pid) = child_running_sleep(seconds) {
                    break pid;
                }
                assert!(std::time::Instant::now() < deadline, "sleep {seconds} didn't start");
                std::thread::sleep(std::time::Duration::from_millis(20));
            };
            pids.push((pid, scope));
        }
        let results: Vec<_> = pids
            .iter()
            .map(|&(pid, scope)| {
                // SAFETY: getsid only reads the session of a pid.
                let session = unsafe { (libc::getsid(pid), libc::getsid(0)) };
                (pid, scope, session, std::fs::read_to_string(format!("/proc/{pid}/cgroup")).unwrap_or_default())
            })
            .collect();
        for &(pid, _) in &pids {
            // SAFETY: the pid is the test's own child command.
            unsafe {
                libc::kill(pid, libc::SIGKILL);
            }
        }
        for (pid, scope, (child_session, own_session), cgroup) in results {
            assert_eq!(child_session, pid, "the launched app leads its own session");
            assert_ne!(child_session, own_session, "the launched app left the shell's session");
            // Moving into app.slice works from inside the user manager's
            // own subtree; a process in a system service stays where it is.
            // SAFETY: getuid has no preconditions.
            let uid = unsafe { libc::getuid() };
            let own = std::fs::read_to_string("/proc/self/cgroup").unwrap_or_default();
            let in_user_manager = own.trim().trim_start_matches("0::").starts_with(&format!("/user.slice/user-{uid}.slice/user@{uid}.service/"));
            if launched_apps_procs().is_some() && !scope && in_user_manager {
                assert!(cgroup.trim().ends_with(&format!("/app.slice/{LAUNCHED_APPS_CGROUP}")), "the launched app runs in {LAUNCHED_APPS_CGROUP}: {cgroup}");
            }
        }
    }

    #[test]
    fn launch_argv_applies_terminal_and_wrapper() {
        let mut o = mandara_config::workflow::LaunchOptions { terminal: "foot".into(), ..Default::default() };
        assert_eq!(launch_argv("htop", true, &o), ["foot", "-e", "htop"]);
        o.wrapper = "uwsm app --".into();
        assert_eq!(launch_argv("zed %U", false, &o), ["uwsm", "app", "--", "zed"]);
        o.terminal = "wezterm start --".into();
        assert_eq!(launch_argv("btop", true, &o), ["uwsm", "app", "--", "wezterm", "start", "--", "btop"]);
    }

    #[test]
    fn origins_from_paths() {
        use std::path::Path;
        assert_eq!(AppOrigin::of(Path::new("/var/lib/flatpak/exports/share/applications/x.desktop"), "x"), AppOrigin::Flatpak);
        assert_eq!(AppOrigin::of(Path::new("/var/lib/snapd/desktop/applications/x.desktop"), "x"), AppOrigin::Snap);
        assert_eq!(AppOrigin::of(Path::new("/usr/share/applications/x.desktop"), "/opt/X.AppImage"), AppOrigin::AppImage);
        assert_eq!(AppOrigin::of(Path::new("/usr/share/applications/x.desktop"), "x"), AppOrigin::System);
        assert_eq!(AppOrigin::System.badge(), None);
    }

    #[test]
    fn exec_parsing_follows_the_spec() {
        assert_eq!(parse_exec("zed %U"), vec!["zed"]);
        assert_eq!(parse_exec(r#"sh -c "echo \"hi\" \$HOME""#), vec!["sh", "-c", r#"echo "hi" $HOME"#]);
        assert_eq!(parse_exec("app --rate 100%% %f"), vec!["app", "--rate", "100%"]);
        assert_eq!(parse_exec(r#""/opt/My App/bin" --x"#), vec!["/opt/My App/bin", "--x"]);
        assert!(parse_exec("   ").is_empty());
    }

    #[test]
    fn calculator() {
        assert_eq!(calculate("2 + 3 * 4"), Some(14.0));
        assert_eq!(calculate("(2 + 3) * 4"), Some(20.0));
        assert_eq!(calculate("2 ^ 3 ^ 2"), Some(512.0));
        assert_eq!(calculate("-3 + 5"), Some(2.0));
        assert_eq!(calculate("10 / 4"), Some(2.5));
        assert_eq!(calculate("1 / 0"), None);
        assert_eq!(calculate("2 +"), None);
        assert_eq!(calculate("hello"), None);
        assert_eq!(calculate("-2^2"), Some(-4.0));
        assert_eq!(calculate("2^-1"), Some(0.5));
        assert_eq!(calculate("10 % 3"), Some(1.0));
        assert_eq!(calculate("50%"), Some(0.5));
        assert_eq!(calculate("200 * 15%"), Some(30.0));
        assert_eq!(calculate("(1+2)%"), Some(0.03));
        assert_eq!(calculate("5!"), Some(120.0));
        assert_eq!(calculate("sqrt(16)^2"), Some(16.0));
        assert_eq!(calculate("sqrt 16 + 1"), Some(5.0));
        assert_eq!(calculate("2 * pi").map(|v| (v * 1e6).round()), Some((std::f64::consts::TAU * 1e6).round()));
        assert_eq!(calculate("1.5e3 + 1"), Some(1501.0));
        assert_eq!(calculate("e").map(|v| (v * 1e3).round()), Some(2718.0));
        assert_eq!(calculate("3 × 4 ÷ 2"), Some(6.0));
        assert_eq!(calculate("2 ** 3"), Some(8.0));
        assert_eq!(calculate("2x3"), Some(6.0));
        assert_eq!(calculate("log(1000)"), Some(3.0));
        assert_eq!(calculate("((2)"), None);
        assert_eq!(calculate("sqrt(-1)"), None);
        assert_eq!(calculate("foo(2)"), None);
    }

    #[test]
    fn discovers_installed_apps() {
        let apps = discover();
        for a in &apps {
            let argv = parse_exec(&a.exec);
            assert!(!a.name.is_empty());
            assert!(argv.iter().all(|w| !(w.len() == 2 && w.starts_with('%'))), "{}: {:?}", a.name, argv);
        }
    }

    /// Empty and absent overrides use the same lazy desktop fallback.
    #[test]
    fn empty_discovery_theme_follows_the_desktop_preference() {
        for configured in [None, Some("")] {
            let calls = std::cell::Cell::new(0);
            assert_eq!(discovery_theme(configured, || { calls.set(calls.get() + 1); Some("Desktop Theme".into()) }), "Desktop Theme");
            assert_eq!(calls.get(), 1);
            assert_eq!(discovery_theme(configured, || None), "hicolor");
        }
        assert_eq!(discovery_theme(Some("Explicit Theme"), || panic!("an explicit theme must not read desktop settings")), "Explicit Theme");
    }

    /// One captured language applies to every desktop entry without changing
    /// process-global localization or the discovery precedence rules.
    #[test]
    fn explicit_discovery_locales_do_not_mix_entry_metadata() {
        let temp = tempfile::tempdir().unwrap();
        let applications = temp.path().join("applications");
        std::fs::create_dir(&applications).unwrap();
        for index in 0..2 {
            std::fs::write(applications.join(format!("demo-{index}.desktop")), format!("[Desktop Entry]\nType=Application\nName=Demo {index}\nName[ar]=مثال {index}\nComment=English comment\nComment[ar]=شرح عربي\nKeywords=demo;\nKeywords[ar]=مثال;\nExec=true\n")).unwrap();
        }
        let roots = [temp.path().to_path_buf()];
        let english = discover_in_for(&roots, mandara_i18n::Lang::En, None);
        let arabic = discover_in_for(&roots, mandara_i18n::Lang::Ar, None);
        let fallback = discover_in_for(&roots, mandara_i18n::Lang::De, None);
        assert_eq!(english.len(), 2);
        assert_eq!(arabic.len(), 2);
        for index in 0..2 {
            assert_eq!(english[index].id, arabic[index].id);
            assert_eq!(english[index].name, format!("Demo {index}"));
            assert_eq!(arabic[index].name, format!("مثال {index}"));
            assert_eq!(arabic[index].comment, "شرح عربي");
            assert!(arabic[index].keywords.contains("demo") && arabic[index].keywords.contains("مثال"));
            assert_eq!(fallback[index].name, english[index].name);
        }
    }
}
