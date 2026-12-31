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
static CHAINS: OnceLock<Mutex<HashMap<(u64, String), std::sync::Arc<[PathBuf]>>>> = OnceLock::new();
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
fn cached_chain(theme: &str) -> std::sync::Arc<[PathBuf]> {
    let chains = CHAINS.get_or_init(Default::default);
    let key = (file_revision(), theme.to_string());
    if let Some(hit) = chains.lock().ok().and_then(|c| c.get(&key).cloned()) {
        return hit;
    }
    let chain: std::sync::Arc<[PathBuf]> = search_chain(theme).into();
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

const SIZES: [&str; 8] = ["scalable", "256", "128", "96", "64", "48", "32", "24"];
/// Where icons live in a theme (`mimetypes` last: file-type icons for the
/// dock's stacks).
const CATEGORIES: [&str; 5] = ["apps", "places", "devices", "status", "mimetypes"];

fn lookup_in(dir: &Path, name: &str, symbolic: bool) -> Option<PathBuf> {
    if symbolic {
        let file = format!("{name}-symbolic.svg");
        let mut candidates = vec![dir.join("symbolic/apps").join(&file)];
        for size in ["scalable", "16", "22", "24", "32"] {
            for cat in CATEGORIES {
                candidates.push(dir.join(size).join(cat).join(&file));
                candidates.push(dir.join(cat).join(size).join(&file));
            }
        }
        return candidates.into_iter().find(|p| p.exists());
    }
    for size in SIZES {
        for cat in CATEGORIES {
            for ext in ["svg", "png"] {
                for p in [dir.join(size).join(cat).join(format!("{name}.{ext}")), dir.join(cat).join(size).join(format!("{name}.{ext}"))] {
                    if p.exists() {
                        return Some(p);
                    }
                }
            }
        }
        // hicolor-style "256x256" directories.
        if size != "scalable" {
            let sized = format!("{size}x{size}");
            for ext in ["png", "svg"] {
                let p = dir.join(&sized).join("apps").join(format!("{name}.{ext}"));
                if p.exists() {
                    return Some(p);
                }
            }
        }
    }
    lookup_any_size(dir, name)
}

/// Pixel size the any-size fallback aims for: the largest size the common
/// list tries, so big launcher and dock icons stay sharp.
const PREFERRED_PIXELS: u32 = 256;

/// Pixel size of a theme size directory (`512x512`, `512x512@2`, `512`,
/// `scalable`), or `None` for anything else.
fn dir_pixels(dir: &str) -> Option<u32> {
    if dir == "scalable" {
        return Some(u32::MAX);
    }
    let (size, scale) = dir.split_once('@').map_or((dir, "1"), |(s, k)| (s, k));
    let side = size.split_once('x').map_or(size, |(w, _)| w);
    Some(side.parse::<u32>().ok()?.saturating_mul(scale.parse().ok()?))
}

/// Lower is better: scalable, then the smallest size at or above
/// [`PREFERRED_PIXELS`], then the largest below it.
fn size_rank(pixels: u32) -> (u8, u32) {
    match pixels {
        u32::MAX => (0, 0),
        p if p >= PREFERRED_PIXELS => (1, p),
        p => (2, u32::MAX - p),
    }
}

/// Every size a theme has, not only [`SIZES`] (icon theme spec: a theme's
/// directories are whatever it declares). Apps that ship one unusual size,
/// such as Flatpaks with only `512x512`, resolve here. Runs only after the
/// common sizes miss, and results are cached by [`resolve`].
fn lookup_any_size(dir: &Path, name: &str) -> Option<PathBuf> {
    let mut best: Option<((u8, u32), PathBuf)> = None;
    let mut consider = |pixels: u32, folder: PathBuf| {
        let rank = size_rank(pixels);
        if best.as_ref().is_some_and(|(r, _)| *r <= rank) {
            return;
        }
        if let Some(p) = ["svg", "png"].iter().map(|ext| folder.join(format!("{name}.{ext}"))).find(|p| p.exists()) {
            best = Some((rank, p));
        }
    };
    for entry in std::fs::read_dir(dir).ok()?.flatten() {
        let entry_name = entry.file_name();
        let Some(entry_name) = entry_name.to_str() else { continue };
        if let Some(pixels) = dir_pixels(entry_name) {
            for cat in CATEGORIES {
                consider(pixels, entry.path().join(cat));
            }
        } else if CATEGORIES.contains(&entry_name) {
            // `apps/512`-style themes.
            for sized in std::fs::read_dir(entry.path()).into_iter().flatten().flatten() {
                if let Some(pixels) = sized.file_name().to_str().and_then(dir_pixels) {
                    consider(pixels, sized.path());
                }
            }
        }
    }
    best.map(|(_, p)| p)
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
        .then(|| chain.iter().find_map(|d| lookup_in(d, name, true)).map(|path| ResolvedIcon { path, symbolic: true }))
        .flatten()
        .or_else(|| chain.iter().find_map(|d| lookup_in(d, name, false)).map(|path| ResolvedIcon { path, symbolic: false }))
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
        assert_eq!(dir_pixels("256x256@2"), Some(512));
        assert_eq!(dir_pixels("symbolic"), None);
    }
}
