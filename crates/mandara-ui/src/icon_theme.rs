//! Freedesktop icon theme lookup honouring the user's installed theme
//! (GTK `gtk-icon-theme-name`, or `appearance.icon_theme` in Mandara's
//! config) and its `Inherits` chain, preferring monochrome `-symbolic` SVGs
//! for the bar so app icons tint with the palette.

use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::{Mutex, OnceLock};

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ResolvedIcon {
    pub path: PathBuf,
    /// A monochrome symbolic SVG (render as a tinted mask).
    pub symbolic: bool,
}

impl ResolvedIcon {
    /// Whether this is an icon Mandara carries, because nothing installed one.
    pub(crate) fn carried(&self) -> bool {
        crate::launcher_art::partner_asset(&self.path).is_some()
    }
}

fn icon_roots() -> Vec<PathBuf> {
    let mut roots = Vec::new();
    if let Some(home) = dirs::home_dir() {
        roots.push(home.join(".icons"));
    }
    if let Some(data) = dirs::data_dir() {
        roots.push(data.join("icons"));
    }
    let system = std::env::var("XDG_DATA_DIRS").unwrap_or_else(|_| "/usr/local/share:/usr/share".into());
    roots.extend(system.split(':').filter(|s| !s.is_empty()).map(|d| PathBuf::from(d).join("icons")));
    roots
}

static OVERRIDE: Mutex<Option<String>> = Mutex::new(None);

/// Sets the icon theme from Mandara's config (`None` follows GTK).
pub fn set_theme_override(theme: Option<String>) {
    if let Ok(mut o) = OVERRIDE.lock() {
        *o = theme.filter(|t| !t.is_empty());
    }
}

/// How long the desktop's icon-theme preference is trusted
/// before re-reading (icons resolve during render; this keeps file I/O off
/// the frame path while still following a theme switch within seconds).
const SYSTEM_THEME_TTL: std::time::Duration = std::time::Duration::from_secs(5);

/// Prefer the explicit selection; otherwise use the current desktop theme.
fn active_theme() -> Option<String> {
    static GTK: Mutex<Option<(std::time::Instant, Option<String>)>> = Mutex::new(None);
    if let Some(theme) = OVERRIDE.lock().ok().and_then(|o| o.clone()) {
        return Some(theme);
    }
    if let Some((at, theme)) = GTK.lock().unwrap_or_else(|e| e.into_inner()).as_ref()
        && at.elapsed() < SYSTEM_THEME_TTL
    {
        return theme.clone();
    }
    let theme = desktop_icon_theme();
    *GTK.lock().unwrap_or_else(|e| e.into_inner()) = Some((std::time::Instant::now(), theme.clone()));
    theme
}

/// The desktop preference, without Mandara's override or lookup cache.
pub fn desktop_icon_theme() -> Option<String> {
    let desktop = std::env::var("XDG_CURRENT_DESKTOP").unwrap_or_default().to_ascii_lowercase();
    let plasma = desktop.split(':').any(|part| matches!(part, "kde" | "plasma" | "kwin"));
    dirs::config_dir().and_then(|config| system_theme(&config, plasma))
}

/// A selected theme needs an index in at least one icon root. An exported
/// application directory alone does not establish an installed theme.
pub fn theme_installed(theme: &str) -> bool {
    theme_installed_in(theme, &icon_roots())
}

fn theme_installed_in(theme: &str, roots: &[PathBuf]) -> bool {
    roots.iter().any(|root| root.join(theme).join("index.theme").is_file())
}

/// The user's GTK icon theme name.
pub fn gtk_icon_theme() -> Option<String> {
    let config = dirs::config_dir()?;
    gtk_theme_in(&config)
}

fn gtk_theme_in(config: &Path) -> Option<String> {
    ["gtk-4.0/settings.ini", "gtk-3.0/settings.ini"].iter().find_map(|f| {
        let text = std::fs::read_to_string(config.join(f)).ok()?;
        ini_preference(&text, "Settings", "gtk-icon-theme-name")
    })
}

fn system_theme(config: &Path, plasma: bool) -> Option<String> {
    let kde = || std::fs::read_to_string(config.join("kdeglobals")).ok().and_then(|text| ini_preference(&text, "Icons", "Theme"));
    if plasma { kde().or_else(|| gtk_theme_in(config)) } else { gtk_theme_in(config).or_else(kde) }
}

fn ini_preference(text: &str, section: &str, key: &str) -> Option<String> {
    let mut active = false;
    let mut value = None;
    for line in text.lines().map(str::trim) {
        if line.starts_with(['#', ';']) { continue; }
        if let Some(name) = line.strip_prefix('[').and_then(|s| s.strip_suffix(']')) { active = name == section; continue; }
        if active && let Some((name, setting)) = line.split_once('=') && name.trim() == key {
            value = Some(setting.trim().trim_matches('"').to_string()).filter(|s| !s.is_empty());
        }
    }
    value
}

/// Every directory of theme `name` across the icon roots. A theme spans
/// all of them (icon theme spec): flatpak's exported `hicolor` holds only
/// flatpak apps, so stopping at the first hit hid every system icon.
fn theme_dirs(name: &str) -> Vec<PathBuf> {
    icon_roots().into_iter().map(|r| r.join(name)).filter(|d| d.is_dir()).collect()
}

fn inherits(dir: &Path) -> Vec<String> {
    std::fs::read_to_string(dir.join("index.theme"))
        .ok()
        .and_then(|t| t.lines().find_map(|l| l.strip_prefix("Inherits=").map(|v| v.split(',').map(|s| s.trim().to_string()).collect())))
        .unwrap_or_default()
}

static FILE_REVISION: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);
static CHAINS: OnceLock<Mutex<HashMap<(u64, String), std::sync::Arc<[ThemeDir]>>>> = OnceLock::new();
static ICON_CACHE: OnceLock<Mutex<ResolveCache>> = OnceLock::new();

/// Installed applications can add icons and theme directories together.
pub(crate) fn refresh_files() {
    FILE_REVISION.fetch_add(1, std::sync::atomic::Ordering::AcqRel);
    if let Some(cache) = ICON_CACHE.get() { *cache.lock().unwrap_or_else(|e| e.into_inner()) = ResolveCache::default(); }
    if let Some(chains) = CHAINS.get() { chains.lock().unwrap_or_else(|e| e.into_inner()).clear(); }
}

/// Counts [`refresh_files`]: what was looked up before it may have changed.
pub(crate) fn file_revision() -> u64 {
    FILE_REVISION.load(std::sync::atomic::Ordering::Acquire)
}

/// [`search_chain`], computed once per theme (it reads every ancestor's
/// `index.theme`; icon misses used to repeat that for each name).
fn cached_chain(theme: &str) -> std::sync::Arc<[ThemeDir]> {
    let chains = CHAINS.get_or_init(Default::default);
    let key = (file_revision(), theme.to_string());
    if let Some(hit) = chains.lock().ok().and_then(|c| c.get(&key).cloned()) {
        return hit;
    }
    let chain: std::sync::Arc<[ThemeDir]> = theme_chain(search_chain(theme));
    if let Ok(mut c) = chains.lock() {
        c.insert(key, chain.clone());
    }
    chain
}

/// Most icon lookups kept (hits and misses). Callers resolve arbitrary names
/// — every process in the processes panel, every tray item — so the cache
/// is bounded; past this size the oldest half is dropped.
const RESOLVE_CACHE_CAPACITY: usize = 1024;

type IconKey = (u64, String, String, bool);

#[derive(Default)]
struct ResolveCache {
    map: HashMap<IconKey, Option<ResolvedIcon>>,
    /// Insertion order, for eviction.
    order: std::collections::VecDeque<IconKey>,
}

impl ResolveCache {
    fn get(&self, key: &IconKey) -> Option<Option<ResolvedIcon>> {
        self.map.get(key).cloned()
    }

    fn insert(&mut self, key: IconKey, value: Option<ResolvedIcon>) {
        if self.map.insert(key.clone(), value).is_none() {
            self.order.push_back(key);
        }
        if self.order.len() > RESOLVE_CACHE_CAPACITY {
            for old in self.order.drain(..RESOLVE_CACHE_CAPACITY / 2) {
                self.map.remove(&old);
            }
            self.map.shrink_to_fit();
        }
    }
}

/// Theme directories to search, in order (theme, its ancestors, hicolor).
pub fn search_chain(theme: &str) -> Vec<PathBuf> {
    let mut chain = Vec::new();
    let mut queue = vec![theme.to_string()];
    let mut seen = std::collections::HashSet::new();
    while let Some(name) = queue.first().cloned() {
        queue.remove(0);
        if !seen.insert(name.clone()) {
            continue;
        }
        let dirs = theme_dirs(&name);
        if let Some(index) = dirs.iter().find(|d| d.join("index.theme").exists()) {
            queue.extend(inherits(index));
        }
        chain.extend(dirs);
    }
    if !seen.contains("hicolor") {
        chain.extend(theme_dirs("hicolor"));
    }
    chain
}

/// [`search_chain`] ready to search. A theme's directories share its one
/// `index.theme`, wherever that lies.
fn theme_chain(dirs: Vec<PathBuf>) -> std::sync::Arc<[ThemeDir]> {
    let index = |dir: &Path| dirs.iter().filter(|other| other.file_name() == dir.file_name()).map(|d| d.join("index.theme")).find(|index| index.is_file());
    let indexes: Vec<_> = dirs.iter().map(|dir| index(dir)).collect();
    dirs.into_iter().zip(indexes).map(|(path, index)| ThemeDir { path, index, folders: OnceLock::new() }).collect()
}

/// The sizes looked at first, and the order of the others' kinds.
const SIZES: [&str; 8] = ["scalable", "256", "128", "96", "64", "48", "32", "24"];
const SYMBOLIC_SIZES: [&str; 5] = ["scalable", "16", "22", "24", "32"];
/// Where most icons live in a theme (`mimetypes` last: file-type icons for
/// the dock's stacks). Folders of any other kind come after these.
const CATEGORIES: [&str; 5] = ["apps", "places", "devices", "status", "mimetypes"];

/// One directory of a theme and the folders of icons in it.
struct ThemeDir {
    path: PathBuf,
    /// Its theme's `index.theme`, here or under another icon root.
    index: Option<PathBuf>,
    /// Listed at the first lookup: whatever layout a theme has, only folders
    /// with something in them are looked into.
    folders: OnceLock<Folders>,
}

struct Folders {
    all: Box<[Folder]>,
    /// Places in `all`, in the order a plain icon is looked for.
    plain: Box<[u16]>,
    /// The same for a symbolic one.
    symbolic: Box<[u16]>,
}

struct Folder {
    /// Below the theme's directory.
    path: Box<str>,
    /// hicolor's `256x256/apps` hold pictures first.
    png_first: bool,
}

/// A folder's place in a search order; lower comes first.
type Order = (u8, usize, u32, usize, u32);

/// The size a folder's icons are drawn for (`u32::MAX`: scalable), and the
/// display scale they are meant for.
type Size = (u32, u32);

impl ThemeDir {
    fn lookup(&self, name: &str, symbolic: bool) -> Option<PathBuf> {
        let folders = self.folders.get_or_init(|| Folders::list(&self.path, self.index.as_deref()));
        let mut at = std::ffi::OsString::with_capacity(self.path.as_os_str().len() + name.len() + FOLDER_ROOM);
        let mut there = |folder: &Folder, end: &str| {
            at.clear();
            at.push(&self.path);
            for part in ["/", &folder.path, "/", name, end] {
                at.push(part);
            }
            Path::new(&at).exists().then(|| PathBuf::from(&at))
        };
        if symbolic {
            return folders.symbolic.iter().find_map(|i| there(&folders.all[usize::from(*i)], "-symbolic.svg"));
        }
        folders.plain.iter().find_map(|i| {
            let f = &folders.all[usize::from(*i)];
            let [first, second] = if f.png_first { [".png", ".svg"] } else { [".svg", ".png"] };
            there(f, first).or_else(|| there(f, second))
        })
    }
}

/// Room for a folder's name and an ending in a path.
const FOLDER_ROOM: usize = 48;

impl Folders {
    /// Every folder of icons in `dir`: those its theme declares, and those
    /// laid out like one (an app's own directory has no index, and some
    /// indexes are behind their theme).
    fn list(dir: &Path, index: Option<&Path>) -> Self {
        let mut found: Vec<(String, Size)> = index.and_then(|index| std::fs::read_to_string(index).ok()).map(|text| declared(&text)).unwrap_or_default();
        let mut known: std::collections::HashSet<String> = found.iter().map(|(path, _)| path.clone()).collect();
        for outer in subfolders(dir) {
            let size = dir_size(&outer);
            for inner in subfolders(&dir.join(&outer)) {
                let Some(size) = size.or_else(|| dir_size(&inner)).or_else(|| (outer == "symbolic").then_some((u32::MAX, 1))) else { continue };
                let path = format!("{outer}/{inner}");
                if known.insert(path.clone()) {
                    found.push((path, size));
                }
            }
        }
        // Most of the folders hicolor declares hold nothing at all. One that
        // can't be listed may still open what is in it.
        let found: Vec<(String, Size, (u64, u64))> = found
            .into_iter()
            .filter_map(|(path, size)| {
                use std::os::unix::fs::MetadataExt as _;
                let at = dir.join(&path);
                let meta = std::fs::metadata(&at).ok().filter(std::fs::Metadata::is_dir)?;
                let empty = std::fs::read_dir(at).is_ok_and(|mut entries| entries.next().is_none());
                (!empty).then(|| (path, size, (meta.dev(), meta.ino())))
            })
            .take(usize::from(u16::MAX))
            .collect();
        // `24x24@2x` is often a link to `24x24`: one visit is enough, under
        // the name that comes first in the order.
        let places = |order: fn(&str, Size) -> Order, holds: fn(&str, Size) -> bool| -> Box<[u16]> {
            let mut places: Vec<u16> = (0..).zip(&found).filter(|(_, (path, size, _))| holds(path, *size)).map(|(i, _)| i).collect();
            places.sort_by_cached_key(|i| order(&found[usize::from(*i)].0, found[usize::from(*i)].1));
            let mut seen = std::collections::HashSet::new();
            places.retain(|i| seen.insert(found[usize::from(*i)].2));
            places.into()
        };
        let (plain, symbolic) = (places(plain_order, |_, _| true), places(symbolic_order, holds_symbolic));
        let all = found.into_iter().map(|(path, ..)| Folder { png_first: sized_apps(&path).is_some(), path: path.into() }).collect();
        Self { all, plain, symbolic }
    }
}

fn subfolders(dir: &Path) -> impl Iterator<Item = String> + use<> {
    std::fs::read_dir(dir).into_iter().flatten().flatten().filter(|e| e.file_type().is_ok_and(|t| t.is_dir() || t.is_symlink())).filter_map(|e| e.file_name().into_string().ok())
}

/// The folders an `index.theme` declares, each with its size.
fn declared(index: &str) -> Vec<(String, Size)> {
    let mut list: Vec<&str> = Vec::new();
    let mut sizes: HashMap<&str, (u32, u32, bool)> = HashMap::new();
    let mut section = "";
    for line in index.lines().map(str::trim) {
        if let Some(name) = line.strip_prefix('[').and_then(|l| l.strip_suffix(']')) {
            section = name;
            continue;
        }
        let Some((key, value)) = line.split_once('=').map(|(k, v)| (k.trim(), v.trim())) else { continue };
        if section == "Icon Theme" {
            if matches!(key, "Directories" | "ScaledDirectories") {
                list.extend(value.split(',').map(str::trim).filter(|folder| !folder.is_empty()));
            }
            continue;
        }
        let size = sizes.entry(section).or_insert((0, 1, false));
        match key {
            "Size" => size.0 = value.parse().unwrap_or_default(),
            "Scale" => size.1 = value.parse().unwrap_or(1),
            "Type" => size.2 = value == "Scalable",
            _ => {}
        }
    }
    list.into_iter()
        // Folders of the theme, never a way out of it.
        .filter(|folder| Path::new(folder).components().all(|part| matches!(part, std::path::Component::Normal(_))))
        .map(|folder| {
            let (size, scale, scalable) = sizes.get(folder).copied().unwrap_or((0, 1, false));
            (folder.to_string(), (if scalable { u32::MAX } else { size }, scale))
        })
        .collect()
}

/// Where `path` stands in `sizes` and [`CATEGORIES`], `24/apps` or
/// `apps/24`, when both are among them.
fn common(path: &str, sizes: &[&str]) -> Option<(usize, usize, u32)> {
    let (outer, inner) = path.split_once('/')?;
    let place = |size: &str, category: &str| Some((sizes.iter().position(|s| *s == size)?, CATEGORIES.iter().position(|c| *c == category)?));
    place(outer, inner).map(|(s, c)| (s, c, 0)).or_else(|| place(inner, outer).map(|(s, c)| (s, c, 1)))
}

/// The size of a hicolor-style `256x256/apps`, by its place in [`SIZES`].
fn sized_apps(path: &str) -> Option<usize> {
    let (width, height) = path.strip_suffix("/apps")?.split_once('x')?;
    (width == height).then(|| SIZES.iter().position(|s| *s == width))?
}

/// The common sizes of the common kinds, then any size of those, then every
/// other folder.
fn plain_order(path: &str, (pixels, scale): Size) -> Order {
    if let Some((size, category, layout)) = common(path, &SIZES) {
        return (0, size, 0, category, layout);
    }
    if let Some(size) = sized_apps(path) {
        return (0, size, 1, 0, 0);
    }
    let category = path.split('/').find_map(|part| CATEGORIES.iter().position(|c| *c == part));
    let (group, distance) = size_rank(pixels, PREFERRED_PIXELS);
    (if category.is_some() { 1 } else { 2 }, usize::from(group), distance, category.unwrap_or_default(), scale)
}

/// The same for symbolic icons, whose own folders come first.
fn symbolic_order(path: &str, (pixels, scale): Size) -> Order {
    if path == "symbolic/apps" {
        return (0, 0, 0, 0, 0);
    }
    if let Some((size, category, layout)) = common(path, &SYMBOLIC_SIZES) {
        return (1, size, 0, category, layout);
    }
    let (group, distance) = size_rank(pixels, SYMBOLIC_PIXELS);
    (if has_symbolic_name(path) { 2 } else { 3 }, usize::from(group), distance, 0, scale)
}

fn has_symbolic_name(path: &str) -> bool {
    path.split('/').any(|part| part == "symbolic")
}

/// Symbolic icons lie in folders of their own or among small ones; the big
/// folders and the copies for dense displays are left out of their search.
fn holds_symbolic(path: &str, (pixels, scale): Size) -> bool {
    scale == 1 && (has_symbolic_name(path) || pixels == u32::MAX || pixels <= 48)
}

/// Pixel sizes aimed for past the common list: the largest size that tries,
/// so big launcher and dock icons stay sharp, and a bar's for symbolic ones.
const PREFERRED_PIXELS: u32 = 256;
const SYMBOLIC_PIXELS: u32 = 16;

/// Size of a theme's size directory (`512x512`, `512x512@2`, `512`,
/// `scalable`), or `None` for anything else.
fn dir_size(dir: &str) -> Option<Size> {
    if dir == "scalable" {
        return Some((u32::MAX, 1));
    }
    let (size, scale) = dir.split_once('@').map_or((dir, "1"), |(s, k)| (s, k.trim_end_matches('x')));
    let side = size.split_once('x').map_or(size, |(w, _)| w);
    Some((side.parse().ok()?, scale.parse().ok()?))
}

/// Lower is better: scalable, then the smallest size at or above `wanted`,
/// then the largest below it.
fn size_rank(pixels: u32, wanted: u32) -> (u8, u32) {
    match pixels {
        u32::MAX => (0, 0),
        p if p >= wanted => (1, p),
        p => (2, u32::MAX - p),
    }
}

/// Resolves an icon name in `theme` (or the user's GTK theme). With
/// `prefer_symbolic`, a monochrome `-symbolic` variant wins when available.
pub fn resolve(name: &str, theme: Option<&str>, prefer_symbolic: bool) -> Option<ResolvedIcon> {
    if name.is_empty() {
        return None;
    }
    let p = Path::new(name);
    let absolute = p.is_absolute();
    // Absolute paths don't depend on the theme (and must not stat the file
    // system on every render either).
    let theme = if absolute { String::new() } else { theme.map(str::to_string).or_else(active_theme).unwrap_or_else(|| "hicolor".into()) };
    let key = (file_revision(), name.to_string(), theme.clone(), prefer_symbolic);
    let cache = ICON_CACHE.get_or_init(Default::default);
    if let Some(hit) = cache.lock().ok().and_then(|c| c.get(&key)) {
        return hit;
    }
    if absolute {
        let found = p.exists().then(|| ResolvedIcon { path: p.to_path_buf(), symbolic: false });
        if let Ok(mut c) = cache.lock() {
            c.insert(key, found.clone());
        }
        return found;
    }
    let chain = cached_chain(&theme);
    let found = (prefer_symbolic)
        .then(|| chain.iter().find_map(|d| d.lookup(name, true)).map(|path| ResolvedIcon { path, symbolic: true }))
        .flatten()
        .or_else(|| chain.iter().find_map(|d| d.lookup(name, false)).map(|path| ResolvedIcon { path, symbolic: false }))
        // Unthemed icons: directly in each icon base directory, then pixmaps
        // (freedesktop icon theme spec, "Icon Lookup").
        .or_else(|| {
            icon_roots().into_iter().chain(std::iter::once(PathBuf::from("/usr/share/pixmaps"))).find_map(|dir| {
                ["svg", "png"].iter().find_map(|ext| {
                    let p = dir.join(format!("{name}.{ext}"));
                    p.exists().then_some(ResolvedIcon { path: p, symbolic: false })
                })
            })
        })
        // An app Mandara works with, installed without its icon.
        .or_else(|| crate::launcher_art::partner_icon(name).map(|path| ResolvedIcon { path: path.into(), symbolic: false }));
    if let Ok(mut c) = cache.lock() {
        c.insert(key, found.clone());
    }
    found
}

/// The distribution's logo icon name (`LOGO=` in os-release).
/// Read once: os-release does not change while the shell runs, and bar
/// icons ask for it on every render.
pub fn distro_logo() -> Option<String> {
    static LOGO: OnceLock<Option<String>> = OnceLock::new();
    LOGO.get_or_init(|| {
        ["/etc/os-release", "/usr/lib/os-release"].iter().find_map(|f| {
            let text = std::fs::read_to_string(f).ok()?;
            text.lines().find_map(|l| l.strip_prefix("LOGO=")).map(|v| v.trim().trim_matches('"').to_string()).filter(|v| !v.is_empty())
        })
    })
    .clone()
}

/// Every icon name available in the active theme chain (sorted, unique).
/// Scanned once per theme, then cached.
pub fn all_names() -> Vec<String> {
    static CACHE: OnceLock<Mutex<HashMap<String, Vec<String>>>> = OnceLock::new();
    let theme = active_theme().unwrap_or_else(|| "hicolor".into());
    let cache = CACHE.get_or_init(Default::default);
    if let Some(names) = cache.lock().ok().and_then(|c| c.get(&theme).cloned()) {
        return names;
    }
    fn walk(dir: &Path, depth: u8, out: &mut std::collections::BTreeSet<String>) {
        let Ok(entries) = std::fs::read_dir(dir) else { return };
        for e in entries.flatten() {
            let p = e.path();
            if p.is_dir() {
                if depth > 0 {
                    walk(&p, depth - 1, out);
                }
            } else if matches!(p.extension().and_then(|x| x.to_str()), Some("svg" | "png"))
                && let Some(stem) = p.file_stem()
            {
                out.insert(stem.to_string_lossy().into_owned());
            }
        }
    }
    let mut set = std::collections::BTreeSet::new();
    for dir in search_chain(&theme) {
        walk(&dir, 3, &mut set);
    }
    let names: Vec<String> = set.into_iter().collect();
    if let Ok(mut c) = cache.lock() {
        c.insert(theme, names.clone());
    }
    names
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn installed_themes_can_span_roots_but_need_an_index() {
        let dir = tempfile::tempdir().unwrap();
        let roots = [dir.path().join("local"), dir.path().join("system")];
        std::fs::create_dir_all(roots[0].join("Fixture")).unwrap();
        assert!(!theme_installed_in("Fixture", &roots));
        std::fs::create_dir_all(roots[1].join("Fixture")).unwrap();
        std::fs::write(roots[1].join("Fixture/index.theme"), "[Icon Theme]\nName=Fixture\n").unwrap();
        assert!(theme_installed_in("Fixture", &roots));
        std::fs::remove_file(roots[1].join("Fixture/index.theme")).unwrap();
        assert!(!theme_installed_in("Fixture", &roots));
    }

    #[test]
    fn hicolor_is_always_in_the_chain() {
        let chain = search_chain("definitely-not-a-theme");
        assert!(chain.iter().all(|d| d.is_dir()));
    }

    #[test]
    fn a_theme_spans_every_icon_root() {
        let dirs = theme_dirs("hicolor");
        assert_eq!(dirs.len(), icon_roots().iter().filter(|r| r.join("hicolor").is_dir()).count());
        let chain = search_chain("hicolor");
        assert!(dirs.iter().all(|d| chain.contains(d)), "every hicolor directory is searched, not just the first");
    }

    #[test]
    fn absolute_paths_and_empty_names() {
        assert!(resolve("", None, true).is_none());
        assert!(resolve("/nonexistent/icon.svg", None, false).is_none());
    }

    #[test]
    fn desktop_icon_preferences_follow_plasma_and_gtk_with_explicit_fallbacks() {
        let dir = tempfile::tempdir().unwrap();
        std::fs::create_dir_all(dir.path().join("gtk-4.0")).unwrap();
        std::fs::write(dir.path().join("gtk-4.0/settings.ini"), "[Other]\ngtk-icon-theme-name=wrong\n[Settings]\ngtk-icon-theme-name=\"GtkTheme\"\n").unwrap();
        std::fs::write(dir.path().join("kdeglobals"), "[General]\nTheme=wrong\n[Icons]\n# Theme=ignored\nTheme=PlasmaTheme\n").unwrap();
        assert_eq!(system_theme(dir.path(), true).as_deref(), Some("PlasmaTheme"));
        assert_eq!(system_theme(dir.path(), false).as_deref(), Some("GtkTheme"));
        std::fs::remove_file(dir.path().join("kdeglobals")).unwrap();
        assert_eq!(system_theme(dir.path(), true).as_deref(), Some("GtkTheme"));
        assert_eq!(ini_preference("[Icons]\nTheme=\n", "Icons", "Theme"), None);
    }
    #[test]
    fn partner_apps_never_lack_an_icon() {
        for app in &crate::launcher_art::PARTNER_APPS {
            for symbolic in [false, true] {
                let found = resolve(app.id, Some("no-such-theme"), symbolic).unwrap();
                assert!(found.path.is_file() || crate::launcher_art::asset(&found.path).is_some(), "{}", app.id);
            }
        }
    }

    #[test]
    fn a_newly_installed_icon_replaces_a_cached_miss() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("new-icon.svg");
        let name = path.to_str().unwrap();
        assert!(resolve(name, None, false).is_none());
        std::fs::write(&path, "<svg xmlns=\"http://www.w3.org/2000/svg\"/>").unwrap();
        refresh_files();
        assert_eq!(resolve(name, None, false).unwrap().path, path);
        std::fs::remove_file(&path).unwrap();
        refresh_files();
        assert!(resolve(name, None, false).is_none());
    }

    /// A lookup in the one directory `dir`, listed anew.
    fn lookup_in(dir: &Path, name: &str, symbolic: bool) -> Option<PathBuf> {
        theme_chain(vec![dir.to_path_buf()])[0].lookup(name, symbolic)
    }

    fn icon(dir: &Path, path: &str) -> PathBuf {
        let path = dir.join(path);
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        std::fs::write(&path, b"<svg/>").unwrap();
        path
    }

    /// Every folder a theme has or declares is searched, also of a kind
    /// Mandara doesn't know, and the common ones still come first.
    #[test]
    fn every_folder_of_a_theme_is_searched() {
        let dir = tempfile::tempdir().unwrap();
        let theme = dir.path();
        let panel = icon(theme, "24x24/panel/keyboard-brightness.svg");
        icon(theme, "16x16/panel/keyboard-brightness.svg");
        for symbolic in [false, true] {
            let found = lookup_in(theme, "keyboard-brightness", symbolic);
            assert_eq!(found, (!symbolic).then(|| panel.clone()), "a plain icon is not a symbolic one");
        }
        let app = icon(theme, "24x24/apps/keyboard-brightness.svg");
        assert_eq!(lookup_in(theme, "keyboard-brightness", false), Some(app));
        // Symbolic ones in any layout: their own folder first, then the
        // size next to a bar's.
        let sized = icon(theme, "16x16/panel/night-light-symbolic.svg");
        icon(theme, "48x48/panel/night-light-symbolic.svg");
        assert_eq!(lookup_in(theme, "night-light", true), Some(sized));
        let own = icon(theme, "symbolic/status/night-light-symbolic.svg");
        assert_eq!(lookup_in(theme, "night-light", true), Some(own));
        // The symbolic folder may be a link to one of the big ones.
        let linked = tempfile::tempdir().unwrap();
        icon(linked.path(), "64/apps/pen-symbolic.svg");
        std::fs::create_dir(linked.path().join("symbolic")).unwrap();
        std::os::unix::fs::symlink("../64/apps", linked.path().join("symbolic/apps")).unwrap();
        assert_eq!(lookup_in(linked.path(), "pen", true), Some(linked.path().join("symbolic/apps/pen-symbolic.svg")));
        // A layout only the index explains.
        let deep = icon(theme, "panel/small/round/eye.svg");
        assert_eq!(lookup_in(theme, "eye", false), None);
        std::fs::write(theme.join("index.theme"), "[Icon Theme]\nDirectories=panel/small/round,missing,../outside\n\n[panel/small/round]\nSize=22\nType=Fixed\n").unwrap();
        assert_eq!(lookup_in(theme, "eye", false), Some(deep));
        // A copy for dense displays only when there is no other.
        let dense = icon(theme, "24x24@2x/panel/dense.svg");
        assert_eq!(lookup_in(theme, "dense", false), Some(dense));
        let usual = icon(theme, "24x24/panel/dense.svg");
        assert_eq!(lookup_in(theme, "dense", false), Some(usual));
        // Another root's part of the theme goes by the same index.
        let other = tempfile::tempdir().unwrap();
        let (here, there) = (other.path().join("a/Fixture"), other.path().join("b/Fixture"));
        let eye = icon(&here, "panel/small/round/eye.svg");
        std::fs::create_dir_all(&there).unwrap();
        std::fs::copy(theme.join("index.theme"), there.join("index.theme")).unwrap();
        assert_eq!(theme_chain(vec![here, there])[0].lookup("eye", false), Some(eye));
    }

    #[test]
    fn an_index_gives_folders_their_size() {
        let index = "[Icon Theme]\nName=F\nDirectories=16x16/panel, up-to-32/status,\nScaledDirectories=16x16@2x/panel\n[16x16/panel]\nSize=16\n[up-to-32/status]\nSize=16\nType=Scalable\n[16x16@2x/panel]\nSize=16\nScale=2\n";
        assert_eq!(declared(index), [("16x16/panel".to_string(), (16, 1)), ("up-to-32/status".to_string(), (u32::MAX, 1)), ("16x16@2x/panel".to_string(), (16, 2))]);
        assert!(declared("[Icon Theme]\nDirectories=/etc,../x\n").is_empty());
    }

    #[test]
    fn icons_shipped_only_at_uncommon_sizes_resolve() {
        let dir = tempfile::tempdir().unwrap();
        let theme = dir.path();
        std::fs::create_dir_all(theme.join("512x512/apps")).unwrap();
        std::fs::write(theme.join("512x512/apps/org.example.Game.png"), b"png").unwrap();
        assert_eq!(lookup_in(theme, "org.example.Game", false), Some(theme.join("512x512/apps/org.example.Game.png")));
        // Closest at or above the preferred size wins over a bigger one.
        std::fs::create_dir_all(theme.join("1024x1024/apps")).unwrap();
        std::fs::write(theme.join("1024x1024/apps/org.example.Game.png"), b"png").unwrap();
        assert_eq!(lookup_in(theme, "org.example.Game", false), Some(theme.join("512x512/apps/org.example.Game.png")));
        // Small-only icons and category-first layouts are found too.
        std::fs::create_dir_all(theme.join("apps/16")).unwrap();
        std::fs::write(theme.join("apps/16/tiny.svg"), b"svg").unwrap();
        assert_eq!(lookup_in(theme, "tiny", false), Some(theme.join("apps/16/tiny.svg")));
        assert_eq!(lookup_in(theme, "missing", false), None);
        assert_eq!(dir_size("256x256@2"), Some((256, 2)));
        assert_eq!(dir_size("24@2x"), Some((24, 2)));
        assert_eq!(dir_size("symbolic"), None);
    }
}
