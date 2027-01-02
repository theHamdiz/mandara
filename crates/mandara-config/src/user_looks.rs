//! Your own Looks: children of a built-in Look, saved in
//! `~/.config/mandara/looks/<id>.toml`, exported and imported as one
//! small portable TOML file.
//!
//! # The model: a delta over the parent
//!
//! A child Look records its built-in **parent** and only what you changed
//! on top of it ([`Delta`]): the Look-owned settings ([`projection`]) whose
//! values differ from the parent's, the ones you unset, and — when the
//! desktop's widgets differ from the parent's (you added, moved, changed or
//! removed one) — the desktop's widgets. Applying the child applies the
//! parent, then the delta. When a
//! future release improves the parent, every setting you didn't change
//! follows it. A child is always one step from a built-in Look: a child of
//! one of your own Looks is recorded against that Look's parent, with the
//! whole difference.
//!
//! # The file
//!
//! ```toml
//! format = 1
//! id = "corniche-dusk-custom"
//! name = "Corniche Dusk · Custom"
//! author = ""
//! parent = "corniche-dusk"
//! created = "2026-11-11"
//! wallpaper_colors = false
//! unset = []
//!
//! [settings.bar]
//! position = "bottom"
//!
//! [settings.typography]
//! ui_font = "Rubik"
//! ```
//!
//! `widgets` (an array of desktop widgets) appears only when the desktop's
//! widgets differ from the parent's.
//!
//! # What a file may hold
//!
//! A Look carries no assets and nothing personal: no images (its palette is
//! a seed, a built-in theme, or "your wallpaper's colors" as a flag that
//! the importer's own wallpaper drives), no file paths, no commands, no
//! output names, no pinned apps, no plugin settings or credentials. On
//! export those are left out; on import a file holding any of them, an
//! unknown key, a value that doesn't fit, a key outside what a Look owns,
//! more than [`MAX_FILE_BYTES`], or a newer [`FORMAT`] is refused. Nothing
//! in a file is ever run. An imported Look gets an id of its own and, when
//! its name is taken, a numbered name.

use std::path::{Path, PathBuf};

use anyhow::{Context as _, Result, bail};
use serde::{Deserialize, Serialize};
use toml::{Table, Value};

use crate::ShellConfig;
use crate::desktop_widgets::{DesktopWidget, WidgetKind};
use crate::looks::{self, LookDef, LookOptions, kept::Kept};

mod tidy;
pub use tidy::tidy_in;

/// The newest file format this build writes and reads (newer files are
/// refused). Since format 2 a Look's desktop widgets leave their digits and
/// calendar to the language; older ones hold what the defaults set then.
/// Since format 3 they are laid out as read from left to right and turned
/// where the language reads the other way ([`looks::mirror`]); older ones
/// hold the places they had on screen.
///
/// Format 4 is a Look that brings a whole desktop ([`UserLook::whole_desktop`])
/// or holds an ornament ([`crate::desktop_widgets::DecorShape::ornament`]).
///
/// Format 5 is a Look that uses a design from after format 4 ([`later`]),
/// format 6 one of a design language ([`LANGUAGE_PATHS`]), format 7 one that
/// leaves your bars or widgets alone ([`UserLook::kept`]).
pub const FORMAT: u32 = 7;
/// The format of a Look that says what it is made of.
const MADE_OF_FORMAT: u32 = 6;
/// The format of a Look with later designs and no language.
const DESIGNS_FORMAT: u32 = 5;
/// The format of a Look that brings a whole desktop.
const WHOLE_FORMAT: u32 = 4;
/// The format of every other Look with widgets, which older versions read.
const WIDGETS_FORMAT: u32 = 3;
/// The first format whose widgets leave digits and dates to the language.
const LANGUAGE_FORMAT: u32 = 2;
/// The format of a Look that holds no widgets, which older versions read.
const PLAIN_FORMAT: u32 = 1;

/// Settings older versions don't have, and the value a Look has when it says
/// nothing of one.
const LATER_STYLE: &[&str] = &["style.list_design", "style.tile_design", "style.badge_shape", "style.press_feedback"];

/// What a Look is made of, and what that is like.
const LANGUAGE_PATHS: &[&str] = &["style.language", "style.glass"];

/// Whether `settings` hold what a version that reads only [`WHOLE_FORMAT`]
/// doesn't know.
fn later(settings: &Table) -> bool {
    let at = |p: &str| crate::profiles::get_path(settings, p);
    let scheme = at("theme.source.variant").and_then(Value::as_str);
    LATER_STYLE.iter().chain(looks::LATER_WHOLE_PATHS).chain(&[CONTRAST]).any(|p| at(p).is_some()) || scheme.is_some_and(|v| ["neutral", "content", "rainbow"].contains(&v))
}

/// The level of contrast, and the switch it was before.
const CONTRAST: &str = "theme.adjustments.contrast";
pub(crate) const CONTRAST_SWITCH: &str = "theme.adjustments.high_contrast";

/// High contrast as the switch alone, which every version reads.
fn plain_contrast(settings: &mut Table) {
    let at = |p: &str| crate::profiles::get_path(settings, p);
    if at(CONTRAST).and_then(Value::as_str) == Some("high") && at(CONTRAST_SWITCH).is_some() {
        crate::profiles::set_path(settings, CONTRAST, None);
    }
}

/// Gives `t` the level of contrast `from` chose with the switch from before
/// the levels. `t` has a level already, from what it held before, and that
/// would win over the switch. A level `from` names itself wins over both.
pub(crate) fn contrast_from_switch(from: &Table, t: &mut Table) {
    let at = |p: &str| crate::profiles::get_path(from, p);
    if let Some(Value::Boolean(high)) = at(CONTRAST_SWITCH) {
        let level = at(CONTRAST).cloned().unwrap_or_else(|| Value::from(if *high { "high" } else { "standard" }));
        crate::profiles::set_path(t, CONTRAST, Some(level));
    }
}

/// Leaves out the [`looks::LATER_WHOLE_PATHS`] that are the default: a Look
/// that says nothing of them means just that.
fn drop_later_defaults(settings: &mut Table) {
    let plain = crate::profiles::to_table(&ShellConfig::default()).unwrap_or_default();
    for path in looks::LATER_WHOLE_PATHS {
        let own = crate::profiles::get_path(settings, path);
        if own.is_some() && own == crate::profiles::get_path(&plain, path) {
            crate::profiles::set_path(settings, path, None);
        }
    }
    settings.retain(|_, v| v.as_table().is_none_or(|t| !t.is_empty()));
}

fn format_of(delta: &Delta) -> u32 {
    if delta.kept.any() {
        return FORMAT;
    }
    if LANGUAGE_PATHS.iter().any(|p| crate::profiles::get_path(&delta.settings, p).is_some()) {
        return MADE_OF_FORMAT;
    }
    if later(&delta.settings) {
        return DESIGNS_FORMAT;
    }
    let ornament = |w: &DesktopWidget| matches!(&w.kind, WidgetKind::Decoration(d) if d.shape.ornament() || d.across);
    if delta.whole_desktop || delta.widgets.iter().flatten().any(ornament) {
        WHOLE_FORMAT
    } else if delta.widgets.is_some() {
        WIDGETS_FORMAT
    } else {
        PLAIN_FORMAT
    }
}

/// Brings an older Look's widgets to [`WIDGETS_FORMAT`]: their digits and dates are
/// left to the language, and places arranged for right to left (`rtl`) are
/// turned to the ones a file holds.
fn upgrade(look: &mut UserLook, rtl: impl FnOnce() -> bool) {
    if look.format >= WIDGETS_FORMAT {
        return;
    }
    let Some(widgets) = &mut look.widgets else { return };
    let language = mandara_i18n::language();
    if look.format < LANGUAGE_FORMAT {
        crate::widget_text::upgrade_items(&mut *widgets, 1, language, |_| true);
    }
    if rtl() {
        widgets.iter_mut().for_each(looks::mirror);
    }
    look.format = WIDGETS_FORMAT;
}

/// In the folder of your Looks: which way the ones from before [`WIDGETS_FORMAT`]
/// were arranged. Kept beside them, and not in them, so an older version
/// you go back to still reads them.
const DIRECTION_FILE: &str = ".direction";
const RIGHT_TO_LEFT: &str = "rtl";
const LEFT_TO_RIGHT: &str = "ltr";

/// Whether older Looks in `dir` were arranged for right to left: what the
/// language read when the first of them was met, so that a later change of
/// language doesn't turn them again.
fn arranged_rtl(dir: &Path) -> bool {
    let path = dir.join(DIRECTION_FILE);
    if let Ok(text) = crate::store::read_to_string_capped(&path, RIGHT_TO_LEFT.len() as u64 + 1) {
        return text.trim() == RIGHT_TO_LEFT;
    }
    let rtl = mandara_i18n::language().is_rtl();
    let text = if rtl { RIGHT_TO_LEFT } else { LEFT_TO_RIGHT };
    if let Err(err) = crate::write_atomic(&path, text.as_bytes()) {
        tracing::warn!("looks: recording which way older Looks read failed: {err:#}");
    }
    rtl
}

/// Largest Look file read or imported.
pub const MAX_FILE_BYTES: usize = 64 * 1024;
/// Longest name and author.
pub const MAX_NAME_CHARS: usize = 64;
/// Longest id (the file name).
pub const MAX_ID_CHARS: usize = 48;
/// Most of your Looks read from the folder.
pub const MAX_LOOKS: usize = 200;
/// Longest string value, and most entries in a list, in a Look's settings.
const MAX_VALUE_CHARS: usize = 256;
const MAX_LIST: usize = 64;
/// The name an exported file ends in.
pub const EXPORT_SUFFIX: &str = ".mandara-look.toml";

/// Everything a Look owns, as config paths ([`projection`]); one that brings
/// a whole desktop also owns [`looks::WHOLE_PATHS`].
const OWNED: &[&str] = &[
    "theme.source",
    "theme.mode",
    "theme.adjustments",
    "bar",
    "side_bars",
    "typography",
    "style",
    "dock.magnification",
    "dock.position",
    "dock.alignment",
    "dock.media_chip",
    "motion.stiffness",
    "motion.damping",
    "motion.mass",
    "motion.speed",
    "motion.choreography",
    "launcher.look",
    "notifications.position",
    "hot_corners.enabled",
    "hot_corners.top_left.action",
    "hot_corners.top_right.action",
    "hot_corners.bottom_left.action",
    "hot_corners.bottom_right.action",
];
/// Bookkeeping and choices of your own inside the owned sections, never
/// part of a Look.
const BOOKKEEPING: &[&str] = &[
    "bar.style_items",
    "bar.layout_items",
    "bar.yours",
    "bar.preset_kept",
    "bar.hidden_items",
    "bar.own_form",
    "side_bars.left.hidden_items",
    "side_bars.right.hidden_items",
    "bar.monitors",
    "side_bars.monitors",
    // Which sliders are visualizers is your choice, like the component
    // designs you keep: no Look carries it.
    "style.slider_visualizer",
    "style.slider_visualizer_style",
    "style.slider_visualizer_rate",
    "style.slider_visualizer_sensitivity",
    "style.slider_visualizer_smoothing",
];
/// Item lists: your own items are taken out of them.
pub(crate) const ZONES: &[&str] = &[
    "bar.left",
    "bar.center",
    "bar.right",
    "side_bars.left.top",
    "side_bars.left.middle",
    "side_bars.left.bottom",
    "side_bars.right.top",
    "side_bars.right.middle",
    "side_bars.right.bottom",
];
/// Keys never written to or read from a Look file, at any depth.
const FORBIDDEN_KEYS: &[&str] = &[
    "command", "monitors", "displays", "path", "file", "exec", "url",
];

/// What a child Look changes on top of its parent.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Delta {
    /// Look-owned settings with your values (nested like the config).
    pub settings: Table,
    /// Look-owned settings you unset (dotted paths).
    pub unset: Vec<String>,
    /// The desktop's widgets, when they differ from the parent's, placed as
    /// in a language read from left to right.
    pub widgets: Option<Vec<DesktopWidget>>,
    /// See [`UserLook::whole_desktop`].
    pub whole_desktop: bool,
    /// See [`UserLook::kept`].
    pub kept: Kept,
}

/// What a Look owns, `whole` when it brings a whole desktop.
fn owned_paths(whole: bool) -> impl Iterator<Item = &'static str> {
    OWNED.iter().chain(whole.then_some(looks::WHOLE_PATHS).into_iter().flatten()).copied()
}

impl Delta {
    pub fn is_empty(&self) -> bool {
        self.settings.is_empty() && self.unset.is_empty() && self.widgets.is_none()
    }

    /// Writes the delta's settings into `c`.
    pub(crate) fn merge_into(&self, c: &mut ShellConfig) {
        if self.settings.is_empty() && self.unset.is_empty() {
            return;
        }
        let Ok(mut t) = crate::profiles::to_table(c) else {
            return;
        };
        let mut set = Vec::new();
        looks::leaves(&self.settings, "", &mut set);
        for (path, v) in set {
            let target = crate::profiles::bar_path(c, &path);
            crate::profiles::set_path(&mut t, &target, Some(v));
        }
        for path in &self.unset {
            let target = crate::profiles::bar_path(c, path);
            crate::profiles::set_path(&mut t, &target, None);
        }
        contrast_from_switch(&self.settings, &mut t);
        match Value::Table(t).try_into::<ShellConfig>() {
            // Which sliders are visualizers is your choice, also when a Look
            // unsets all of `style`.
            Ok(mut next) => {
                next.style.keep_slider_visualizers(&c.style);
                *c = next;
            }
            Err(err) => tracing::warn!("looks: your look's settings don't fit this version: {err}"),
        }
    }
}

/// FNV-1a, 64 bit: a fingerprint stable across builds.
pub fn fnv1a(bytes: &[u8]) -> u64 {
    bytes.iter().fold(0xcbf2_9ce4_8422_2325_u64, |h, b| {
        (h ^ u64::from(*b)).wrapping_mul(0x0000_0100_0000_01b3)
    })
}

/// The Look-owned part of `cfg`: [`OWNED`] without the bookkeeping, your
/// own bar items taken out of the item lists, and the light / dark mode
/// left out while something else (the clock, the desktop) decides it.
pub fn projection(cfg: &ShellConfig) -> Table {
    let Ok(full) = crate::profiles::to_table(cfg) else {
        return Table::new();
    };
    let mut out = Table::new();
    for p in owned_paths(cfg.looks.whole_desktop) {
        // Stored under the portable `bar...` name (see `profiles::bar_path`),
        // read from whichever bar is primary right now.
        let target = crate::profiles::bar_path(cfg, p);
        if let Some(v) = crate::profiles::get_path(&full, &target) {
            crate::profiles::set_path(&mut out, p, Some(v.clone()));
        }
    }
    if cfg.theme.auto != crate::ThemeAuto::Manual {
        crate::profiles::set_path(&mut out, "theme.mode", None);
    }
    for b in BOOKKEEPING {
        crate::profiles::set_path(&mut out, b, None);
    }
    cfg.looks.kept.leave_out(&mut out);
    let yours: Vec<String> = crate::bar_items::yours(cfg)
        .into_iter()
        .map(|m| m.id)
        .collect();
    for z in ZONES {
        if let Some(Value::Array(list)) = crate::profiles::get_path(&out, z) {
            let kept: Vec<Value> = list
                .iter()
                .filter(|v| !v.as_str().is_some_and(|s| yours.iter().any(|y| y == s)))
                .cloned()
                .collect();
            crate::profiles::set_path(&mut out, z, Some(Value::Array(kept)));
        }
    }
    out
}

/// Fingerprint of what the active Look owns in `cfg`: its settings
/// ([`projection`]) and the desktop's widgets of the kinds a Look carries
/// ([`portable_kind`]: adding, moving or removing one is a change to it).
pub fn owned_print(cfg: &ShellConfig) -> String {
    let mut text = toml::to_string(&projection(cfg)).unwrap_or_default();
    let widgets = cfg.desktop.widgets.items.iter().filter(|w| !cfg.looks.kept.widgets && portable_kind(&w.kind));
    for w in widgets {
        text.push('|');
        text.push_str(&w.id);
        text.push(':');
        text.push_str(&looks::widget_print(w));
    }
    format!("{:016x}", fnv1a(text.as_bytes()))
}

/// `a`'s values that differ from `b`'s (recursing through tables), and the
/// paths `b` has that `a` lacks.
fn diff(a: &Table, b: &Table, prefix: &str, set: &mut Table, unset: &mut Vec<String>) {
    for (k, v) in a {
        let path = if prefix.is_empty() {
            k.clone()
        } else {
            format!("{prefix}.{k}")
        };
        match (v, b.get(k)) {
            (Value::Table(x), Some(Value::Table(y))) => {
                let mut sub = Table::new();
                diff(x, y, &path, &mut sub, unset);
                if !sub.is_empty() {
                    set.insert(k.clone(), Value::Table(sub));
                }
            }
            (v, Some(w)) if v == w => {}
            (v, _) => {
                set.insert(k.clone(), v.clone());
            }
        }
    }
    for k in b.keys().filter(|k| !a.contains_key(*k)) {
        unset.push(if prefix.is_empty() {
            k.clone()
        } else {
            format!("{prefix}.{k}")
        });
    }
}

/// What `cfg` changes over `parent` applied to it: the Look-owned
/// settings, and the desktop's widgets when they differ from the parent's.
pub fn delta_over(parent: &LookDef, cfg: &ShellConfig) -> Delta {
    let base = parent.apply(
        cfg,
        LookOptions {
            wallpaper_colors: cfg.looks.wallpaper_colors,
        },
    );
    let (mut settings, mut unset) = (Table::new(), Vec::new());
    let mut parents = projection(&base);
    cfg.looks.kept.leave_out(&mut parents);
    diff(
        &projection(cfg),
        &parents,
        "",
        &mut settings,
        &mut unset,
    );
    // A palette from the wallpaper is the flag, not the file.
    if matches!(
        cfg.theme.source,
        mandara_theme::ThemeSource::Wallpaper { .. }
    ) {
        if let Some(Value::Table(theme)) = settings.get_mut("theme") {
            theme.remove("source");
        }
        unset.retain(|u| !u.starts_with("theme.source"));
    }
    whole_source(&mut settings, &projection(cfg));
    if let Some(Value::Table(theme)) = settings.get("theme")
        && theme.is_empty()
    {
        settings.remove("theme");
    }
    if parent.motion.is_some() {
        pin_spring(&mut settings, &projection(cfg));
    }
    plain_contrast(&mut settings);
    // No built-in Look says how large titles are, or what everything is made
    // of, so nothing tells yours apart from the parent's.
    let own = projection(cfg);
    for path in looks::LATER_WHOLE_PATHS.iter().filter(|p| p.starts_with("typography.") || p.starts_with("style.")) {
        if let Some(v) = crate::profiles::get_path(&own, path) {
            crate::profiles::set_path(&mut settings, path, Some(v.clone()));
        }
    }
    drop_later_defaults(&mut settings);
    // The desktop's widgets (the kinds a Look file holds), unless they are
    // still exactly the parent's own.
    let now: Vec<DesktopWidget> = cfg
        .desktop
        .widgets
        .items
        .iter()
        .filter(|w| portable_kind(&w.kind))
        .cloned()
        .map(portable_widget)
        .collect();
    let parents: Vec<String> = base
        .desktop
        .widgets
        .items
        .iter()
        .cloned()
        .map(|w| looks::widget_print(&portable_widget(w)))
        .collect();
    let same = now.iter().map(looks::widget_print).eq(parents);
    let widgets = (!same && !cfg.looks.kept.widgets).then(|| {
        let mut held = now;
        if cfg.general.locale.is_rtl() {
            held.iter_mut().for_each(looks::mirror);
        }
        held
    });
    Delta {
        settings,
        unset,
        widgets,
        whole_desktop: cfg.looks.whole_desktop,
        kept: cfg.looks.kept,
    }
}

/// One of your Looks.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct UserLook {
    pub format: u32,
    pub id: String,
    pub name: String,
    #[serde(default)]
    pub author: String,
    /// The built-in Look it derives from.
    pub parent: String,
    /// When it was made (`YYYY-MM-DD`).
    #[serde(default)]
    pub created: String,
    /// Its palette comes from the wallpaper (the parent's scheme variant).
    #[serde(default)]
    pub wallpaper_colors: bool,
    /// It is composed as one picture, as the made ones are
    /// ([`crate::look_maker`]): while it is on, your own desktop widgets are
    /// set aside ([`looks::aside`]), and it says how every surface looks
    /// ([`looks::WHOLE_PATHS`]).
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub whole_desktop: bool,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub unset: Vec<String>,
    /// What of your desktop it leaves as you have it.
    #[serde(default, skip_serializing_if = "Kept::nothing")]
    pub kept: Kept,
    #[serde(default)]
    pub settings: Table,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub widgets: Option<Vec<DesktopWidget>>,
}

/// A cheap entry for the gallery: no settings, no widgets.
#[derive(Clone, Debug, PartialEq)]
pub struct Descriptor {
    pub id: String,
    pub name: String,
    pub author: String,
    pub parent: &'static LookDef,
}

impl UserLook {
    pub fn parent(&self) -> Option<&'static LookDef> {
        looks::find(&self.parent)
    }

    /// Whether this Look may set `path`.
    fn owns(&self, path: &str) -> bool {
        owned(path, self.whole_desktop) && !self.kept.holds(path)
    }

    /// Whether this Look has a value of its own for the setting at `path`.
    pub(crate) fn sets(&self, path: &str) -> bool {
        crate::profiles::get_path(&self.settings, path).is_some()
    }

    pub fn delta(&self) -> Delta {
        Delta {
            settings: self.settings.clone(),
            unset: self.unset.clone(),
            widgets: self.widgets.clone(),
            whole_desktop: self.whole_desktop,
            kept: self.kept,
        }
    }

    pub fn descriptor(&self) -> Option<Descriptor> {
        Some(Descriptor {
            id: self.id.clone(),
            name: self.name.clone(),
            author: self.author.clone(),
            parent: self.parent()?,
        })
    }

    /// `cfg` with this Look applied: the parent, then your changes.
    pub fn apply(&self, cfg: &ShellConfig, opts: LookOptions) -> Result<ShellConfig> {
        let parent = self
            .parent()
            .with_context(|| format!("the look {:?} is not in this version", self.parent))?;
        let opts = LookOptions {
            wallpaper_colors: opts.wallpaper_colors || self.wallpaper_colors,
        };
        Ok(parent.apply_layered(cfg, opts, Some(&self.delta()), &self.id))
    }

    /// A new child of `parent` holding `delta`, named after it.
    pub fn child(parent: &'static LookDef, delta: Delta, taken: &[String], created: &str) -> Self {
        let mut name = format!("{} · Custom", parent.name);
        let mut n = 2;
        while taken.iter().any(|t| t.eq_ignore_ascii_case(&name)) {
            name = format!("{} · Custom {n}", parent.name);
            n += 1;
        }
        let mut look = UserLook {
            format: format_of(&delta),
            id: String::new(),
            name,
            author: String::new(),
            parent: parent.id.into(),
            created: created.into(),
            wallpaper_colors: false,
            whole_desktop: delta.whole_desktop,
            kept: delta.kept,
            unset: delta.unset,
            settings: delta.settings,
            widgets: delta.widgets,
        };
        look.id = unique_id(&look.name, &[]);
        look
    }

    pub fn set_delta(&mut self, delta: Delta) {
        self.format = format_of(&delta);
        self.settings = delta.settings;
        self.unset = delta.unset;
        self.whole_desktop = delta.whole_desktop;
        self.kept = delta.kept;
        self.widgets = delta.widgets;
    }

    /// The file text (always the safe subset: [`sanitize`]).
    pub fn to_text(&self) -> Result<String> {
        let mut clean = self.clone();
        sanitize(&mut clean);
        Ok(format!(
            "# A Mandara Look (Studio → Themes → Looks, `mandara msg look import`).\n{}",
            toml::to_string(&clean).context("writing the look")?
        ))
    }
}

/// `name` as a Look can have it (`None`: nothing is left of it).
pub(crate) fn clean_name(name: &str) -> Option<String> {
    let name: String = name.chars().filter(|c| !c.is_control()).take(MAX_NAME_CHARS).collect();
    let name = name.trim();
    (!name.is_empty()).then(|| name.to_string())
}

/// `name` as it is saved, or with the next number when a Look among `taken`
/// has it.
pub fn free_name(name: &str, taken: &[String]) -> String {
    let name = &clean_name(name).unwrap_or_default();
    let used = |name: &str| taken.iter().any(|t| t.to_lowercase() == name.to_lowercase()) || looks::LOOKS.iter().any(|l| l.name.eq_ignore_ascii_case(name));
    let numbered = |n: u32| {
        let ending = format!(" {n}");
        let kept: String = name.chars().take(MAX_NAME_CHARS - ending.len()).collect();
        format!("{}{ending}", kept.trim_end())
    };
    std::iter::once(name.to_string()).chain((2..).map(numbered)).find(|n| !used(n)).unwrap_or_default()
}

/// A file-name-safe id from `name`, unlike the built-in ids and `taken`.
pub fn unique_id(name: &str, taken: &[String]) -> String {
    let base: String = crate::profiles::slug(name)
        .chars()
        .filter(|c| c.is_ascii_alphanumeric() || *c == '-')
        .take(MAX_ID_CHARS - 4)
        .collect();
    let base = base.trim_matches('-').to_string();
    let base = if base.is_empty() {
        "look".to_string()
    } else {
        base
    };
    let free = |id: &str| looks::find(id).is_none() && !taken.iter().any(|t| t == id);
    if free(&base) {
        return base;
    }
    (2..)
        .map(|n| format!("{base}-{n}"))
        .find(|id| free(id))
        .unwrap_or(base)
}

/// Whether `id` is a safe file-name id (lowercase letters, digits, `-`).
pub fn valid_id(id: &str) -> bool {
    !id.is_empty()
        && id.len() <= MAX_ID_CHARS
        && id
            .chars()
            .all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || c == '-')
        && !id.starts_with('-')
}

/// A widget as a Look may carry it: on every display.
fn portable_widget(mut w: DesktopWidget) -> DesktopWidget {
    w.place.displays.clear();
    w
}

/// The widgets on `cfg`'s desktop that a Look carries, in order.
pub(crate) fn portable_widgets(cfg: &mut ShellConfig) -> impl Iterator<Item = &mut DesktopWidget> {
    cfg.desktop.widgets.items.iter_mut().filter(|w| portable_kind(&w.kind))
}

/// Widget kinds a Look may carry (no images, no personal data). Applying
/// a Look replaces these on the desktop and leaves every other kind (notes,
/// to-dos, photos, weather, plugin cards…) where it is.
pub fn portable_kind(kind: &WidgetKind) -> bool {
    match kind {
        WidgetKind::Clock(_)
        | WidgetKind::Monitor(_)
        | WidgetKind::Visualizer(_)
        | WidgetKind::Date(_)
        | WidgetKind::Progress(_)
        | WidgetKind::Decoration(_) => true,
        WidgetKind::Card(c) => [
            crate::desktop_cards::NOW_PLAYING,
            crate::desktop_cards::CALENDAR,
            crate::desktop_cards::WAVE,
            crate::desktop_cards::FRAMED_BARS,
            crate::desktop_cards::MIRRORED_BARS,
        ]
        .contains(&c.card.as_str()),
        _ => false,
    }
}

fn drop_forbidden(t: &mut Table) {
    t.retain(|k, _| !FORBIDDEN_KEYS.contains(&k));
    for (_, v) in t.iter_mut() {
        if let Value::Table(sub) = v {
            drop_forbidden(sub);
        }
    }
}

/// Leaves out what a Look file never holds: a wallpaper palette's image
/// (kept as the flag), a theme that isn't built in, forbidden keys, keys
/// outside what a Look owns, and widgets that aren't portable.
pub fn sanitize(look: &mut UserLook) {
    if let Some(Value::Table(theme)) = look.settings.get_mut("theme")
        && let Some(Value::Table(src)) = theme.get("source")
    {
        let kind = src.get("kind").and_then(Value::as_str).unwrap_or_default();
        let builtin = src
            .get("preset")
            .and_then(Value::as_str)
            .is_some_and(builtin_theme);
        if kind == "wallpaper" {
            look.wallpaper_colors = true;
            theme.remove("source");
        } else if kind == "preset" && !builtin {
            theme.remove("source");
        }
    }
    drop_forbidden(&mut look.settings);
    let mut leaves = Vec::new();
    looks::leaves(&look.settings, "", &mut leaves);
    for (path, value) in leaves {
        // (Reading the file refuses a corner that runs a command.)
        if !look.owns(&path) || runs_command(&path, &value) {
            crate::profiles::set_path(&mut look.settings, &path, None);
        }
    }
    prune(&mut look.settings);
    let mut unset = std::mem::take(&mut look.unset);
    unset.retain(|p| look.owns(p));
    look.unset = unset;
    if look.kept.widgets {
        look.widgets = None;
    }
    if let Some(w) = &mut look.widgets {
        w.retain(|w| portable_kind(&w.kind));
        for x in w.iter_mut() {
            x.place.displays.clear();
        }
    }
}

/// Drops tables left empty.
fn prune(t: &mut Table) {
    for (_, v) in t.iter_mut() {
        if let Value::Table(sub) = v {
            prune(sub);
        }
    }
    t.retain(|_, v| !matches!(v, Value::Table(sub) if sub.is_empty()));
}

fn builtin_theme(id: &str) -> bool {
    mandara_theme::catalog::builtin().iter().any(|t| t.id == id)
}

/// Whether a leaf would have the shell run a command: a binding (a hot
/// corner, the bar's middle click) set to `command`. The command itself
/// never travels in a Look, so applying one would run whatever you saved.
fn runs_command(path: &str, v: &Value) -> bool {
    (path == "action" || path.ends_with(".action")) && v.as_str() == Some("command")
}

/// Whether `path` lies inside what a Look owns (and isn't bookkeeping).
fn owned(path: &str, whole: bool) -> bool {
    let inside = |root: &str| path == root || path.starts_with(&format!("{root}."));
    owned_paths(whole).any(inside)
        && !BOOKKEEPING.iter().any(|b| inside(b))
        && !path.split('.').any(|k| FORBIDDEN_KEYS.contains(&k))
}

fn check_text(what: &str, s: &str, max: usize, empty_ok: bool) -> Result<()> {
    if (!empty_ok && s.trim().is_empty())
        || s.chars().count() > max
        || s.chars().any(char::is_control)
    {
        bail!("the look's {what} is empty, too long or has control characters");
    }
    Ok(())
}

/// Values that could name a file or reach outside: paths, `..`, `~`.
fn path_like(s: &str) -> bool {
    s.contains('/') || s.contains('\\') || s.contains("..") || s.starts_with('~')
}

fn check_value(path: &str, v: &Value) -> Result<()> {
    match v {
        Value::String(s) => {
            if s.chars().count() > MAX_VALUE_CHARS
                || path_like(s)
                || s.chars().any(char::is_control)
            {
                bail!("{path}: this value isn't allowed in a look");
            }
        }
        Value::Array(a) => {
            if a.len() > MAX_LIST {
                bail!("{path}: too many entries");
            }
            for x in a {
                check_value(path, x)?;
            }
        }
        Value::Table(t) => {
            for (k, x) in t {
                check_value(&format!("{path}.{k}"), x)?;
            }
        }
        Value::Float(f) if !f.is_finite() => bail!("{path}: not a number"),
        _ => {}
    }
    Ok(())
}

/// Reads and strictly checks a Look file's text (see the module docs).
pub fn parse(text: &str) -> Result<UserLook> {
    parse_arranged(text, || mandara_i18n::language().is_rtl())
}

/// [`parse`], for a file whose older widgets were arranged for right to left
/// when `rtl` says so.
fn parse_arranged(text: &str, rtl: impl FnOnce() -> bool) -> Result<UserLook> {
    if text.len() > MAX_FILE_BYTES {
        bail!(
            "the file is larger than a look can be ({} KiB)",
            MAX_FILE_BYTES / 1024
        );
    }
    let mut look: UserLook = toml::from_str(text).context("this is not a Mandara look file")?;
    if look.format == 0 || look.format > FORMAT {
        bail!(
            "this look was made by a newer Mandara (format {}); update to import it",
            look.format
        );
    }
    upgrade(&mut look, rtl);
    check_text("name", &look.name, MAX_NAME_CHARS, false)?;
    check_text("author", &look.author, MAX_NAME_CHARS, true)?;
    check_text("date", &look.created, MAX_NAME_CHARS, true)?;
    if !valid_id(&look.id) {
        bail!("the look's id {:?} isn't a plain name", look.id);
    }
    let Some(parent) = looks::find(&look.parent) else {
        bail!(
            "the look is based on {:?}, which this version doesn't have",
            look.parent
        )
    };
    let mut leaves = Vec::new();
    looks::leaves(&look.settings, "", &mut leaves);
    if leaves.len() > MAX_LOOKS * 4 {
        bail!("the look changes too many settings");
    }
    for (path, v) in &leaves {
        if !look.owns(path) {
            bail!("{path}: a look can't change this setting");
        }
        check_value(path, v)?;
        if runs_command(path, v) {
            bail!("{path}: a look can't run commands");
        }
    }
    // Looks from before 0.72 may hold only the part of their colours that
    // differs from their parent's.
    if let Some(Value::Table(src)) = source_of(&mut look.settings)
        && !src.contains_key("kind")
        && let Some(Value::Table(whole)) = source_of(&mut projection(&parent.apply(&ShellConfig::default(), LookOptions::default())))
    {
        for (key, v) in whole.iter() {
            src.entry(key.clone()).or_insert_with(|| v.clone());
        }
    }
    if let Some(Value::Table(theme)) = look.settings.get("theme")
        && let Some(Value::Table(src)) = theme.get("source")
    {
        match src.get("kind").and_then(Value::as_str) {
            Some("seed") => {}
            Some("preset")
                if src
                    .get("preset")
                    .and_then(Value::as_str)
                    .is_some_and(builtin_theme) => {}
            _ => bail!(
                "theme.source: a look's colours come from a seed, a built-in theme or your wallpaper"
            ),
        }
    }
    if look.unset.len() > MAX_LIST {
        bail!("the look unsets too many settings");
    }
    for path in &look.unset {
        if !look.owns(path) || path_like(path) {
            bail!("{path}: a look can't change this setting");
        }
    }
    if let Some(widgets) = &look.widgets {
        if widgets.len() > crate::desktop_widgets::ranges::MAX_WIDGETS {
            bail!("the look has too many desktop widgets");
        }
        for w in widgets {
            if !portable_kind(&w.kind) || !w.place.displays.is_empty() {
                bail!("a look can't carry this desktop widget ({})", w.kind.id());
            }
            let t = Table::try_from(w).context("a desktop widget")?;
            check_value("widgets", &Value::Table(t))?;
        }
    }
    // Every value must fit: applied over the parent, each reads back as
    // written (an unknown key or a wrong value doesn't).
    let applied = parent.apply_layered(
        &ShellConfig::default(),
        LookOptions::default(),
        Some(&look.delta()),
        &look.id,
    );
    let back = crate::profiles::to_table(&applied)?;
    for (path, v) in &leaves {
        if ZONES.contains(&path.as_str()) {
            continue;
        }
        // A Look names the primary bar portably (`bar...`); the config holds
        // it under its id (`bars.<id>...`).
        let held = crate::profiles::bar_path(&applied, path);
        if crate::profiles::get_path(&back, &held) != Some(v) {
            bail!("{path}: this value doesn't fit");
        }
    }
    upgrade_motion(&mut look, parent);
    Ok(look)
}

/// Where the colours of `settings` come from.
fn source_of(settings: &mut Table) -> Option<&mut Value> {
    settings.get_mut("theme")?.as_table_mut()?.get_mut("source")
}

/// Writes all of `full`'s colour source into `settings` when it holds any: a
/// seed's colour says nothing without its kind.
fn whole_source(settings: &mut Table, full: &Table) {
    if let Some(own) = source_of(settings)
        && let Some(all) = crate::profiles::get_path(full, "theme.source")
    {
        *own = all.clone();
    }
}

/// Writes what `cfg` has in the Look-owned `sections` into `delta`, whether
/// the parent has it too or not. A parent that leaves a section as you have
/// it never makes a difference there, so nothing else would hold it.
pub(crate) fn hold(delta: &mut Delta, cfg: &ShellConfig, sections: &[&str]) {
    let full = projection(cfg);
    for section in sections {
        if let Some(value) = crate::profiles::get_path(&full, section) {
            crate::profiles::set_path(&mut delta.settings, section, Some(value.clone()));
        }
    }
}

/// All of `cfg` as a Look over `parent`, with what the parent would leave as
/// it finds it.
pub fn whole_setup(parent: &'static LookDef, cfg: &ShellConfig, taken: &[String], created: &str) -> UserLook {
    let mut delta = delta_over(parent, cfg);
    hold(&mut delta, cfg, &parent.leaves_alone());
    let mut look = UserLook::child(parent, Delta::default(), taken, created);
    look.take(delta, cfg);
    look
}

/// What `cfg` changes on `parent`, with what only `active` holds (the parent
/// leaves it as it finds it) as it is now. A Look that brings a whole desktop
/// holds what of that you see; where notifications pop up, what the corners do
/// and which edge the dock is on stay yours.
pub fn delta_with_held(parent: &'static LookDef, cfg: &ShellConfig, active: Option<&UserLook>) -> Delta {
    let mut delta = delta_over(parent, cfg);
    let whole = cfg.looks.whole_desktop;
    // One tried on in an older version didn't say so yet.
    let trial = crate::look_maker::trying(cfg).is_some();
    let held: Vec<_> = parent.leaves_alone().into_iter().filter(|s| whole && ["motion", "launcher.look", "dock.magnification"].contains(s) || trial && *s == "motion" || active.is_some_and(|l| l.sets(s))).collect();
    hold(&mut delta, cfg, &held);
    if !whole {
        // A Look that said how large titles are goes on saying it, also once
        // that is the default: left out, it would mean "as you have it".
        let said: Vec<_> = looks::LATER_WHOLE_PATHS.iter().copied().filter(|p| active.is_some_and(|l| l.sets(p))).collect();
        hold(&mut delta, cfg, &said);
    }
    if whole {
        hold(&mut delta, cfg, looks::WHOLE_BAR_PATHS);
        for path in ["hot_corners", "notifications.position"].into_iter().filter(|path| !active.is_some_and(|l| l.sets(path))) {
            if crate::profiles::get_path(&delta.settings, path).is_some() {
                crate::profiles::set_path(&mut delta.settings, path, None);
            }
            delta.unset.retain(|u| !u.starts_with(path));
        }
        drop_later_defaults(&mut delta.settings);
        delta.settings.retain(|_, v| v.as_table().is_none_or(|t| !t.is_empty()));
    }
    delta
}

/// The spring fields of `[motion]` a Look owns.
const SPRING_KEYS: [&str; 4] = ["stiffness", "damping", "mass", "speed"];

/// Writes every spring field of `full`'s `[motion]` into `settings` when
/// it holds any: a Look over a preset keeps the whole spring it was saved
/// with, so it plays the same however that preset is tuned later (and in
/// older releases). Only Looks from before the presets got quicker hold
/// part of one ([`upgrade_motion`]).
fn pin_spring(settings: &mut Table, full: &Table) {
    let (Some(Value::Table(own)), Some(Value::Table(all))) = (settings.get_mut("motion"), full.get("motion")) else {
        return;
    };
    if !SPRING_KEYS.iter().any(|k| own.contains_key(*k)) {
        return;
    }
    for key in SPRING_KEYS {
        if let Some(v) = all.get(key) {
            own.insert(key.into(), v.clone());
        }
    }
}

/// A Look saved before the presets got quicker holds, of its spring, only
/// the values that differed from its parent's preset as it was then
/// ([`crate::motion::Preset::legacy_values`]). The ones it left out are
/// pinned to those, so it plays the spring it was saved with, and a spring
/// that is exactly a preset's earlier one takes that preset's current
/// values, as `[motion]` does on upgrade ([`crate::upgrade`]). A Look
/// written since holds all of its spring or none ([`pin_spring`]), and
/// stays as it is.
fn upgrade_motion(look: &mut UserLook, parent: &LookDef) {
    let Some(preset) = parent.motion else { return };
    let Some(Value::Table(own)) = look.settings.get_mut("motion") else { return };
    let held = SPRING_KEYS.iter().filter(|k| own.contains_key(**k)).count();
    if held == 0 || held == SPRING_KEYS.len() {
        return;
    }
    let was = preset.legacy_values().unwrap_or_else(|| preset.values());
    let mut m = crate::motion::MotionConfig::default();
    (m.stiffness, m.damping, m.mass, m.speed, m.choreography) = (was.stiffness, was.damping, was.mass, was.speed, was.choreography);
    for (key, field) in SPRING_KEYS.into_iter().zip([&mut m.stiffness, &mut m.damping, &mut m.mass, &mut m.speed]) {
        if let Some(v) = own.get(key).and_then(|v| v.as_float().or_else(|| v.as_integer().map(|i| i as f64))) {
            *field = v as f32;
        }
    }
    m.upgrade_preset();
    let now = preset.values();
    let spring = [("stiffness", m.stiffness, now.stiffness), ("damping", m.damping, now.damping), ("mass", m.mass, now.mass), ("speed", m.speed, now.speed)];
    let follows = spring.iter().all(|(_, value, parent_value)| value == parent_value);
    for (key, value, _) in spring {
        if follows {
            own.remove(key);
        } else if let Ok(v) = Value::try_from(value) {
            own.insert(key.into(), v);
        }
    }
    if own.is_empty() {
        look.settings.remove("motion");
    }
}

/// An imported Look's own id and name: a fresh id, and a numbered name
/// when one of `existing` has it. `taken`: the ids in use ([`taken_ids`]).
pub fn adopt(mut look: UserLook, existing: &[UserLook], taken: &[String]) -> UserLook {
    let names: Vec<&str> = existing
        .iter()
        .map(|l| l.name.as_str())
        .chain(looks::LOOKS.iter().map(|l| l.name))
        .collect();
    if names.iter().any(|n| n.eq_ignore_ascii_case(&look.name)) {
        let base = look.name.clone();
        look.name = (2..)
            .map(|n| format!("{base} ({n})"))
            .find(|c| !names.iter().any(|n| n.eq_ignore_ascii_case(c)))
            .unwrap_or(base);
    }
    look.id = unique_id(&look.name, taken);
    sanitize(&mut look);
    look
}

/// A built-in Look as a file (no changes over itself).
pub fn builtin_file(look: &LookDef, created: &str) -> UserLook {
    UserLook {
        format: PLAIN_FORMAT,
        id: look.id.into(),
        name: look.name.into(),
        author: String::new(),
        parent: look.id.into(),
        created: created.into(),
        wallpaper_colors: false,
        whole_desktop: false,
        kept: Kept::default(),
        unset: Vec::new(),
        settings: Table::new(),
        widgets: None,
    }
}

// ── The folder ──────────────────────────────────────────────────────────

/// `~/.config/mandara/looks`.
pub fn looks_dir() -> PathBuf {
    crate::paths::config_dir().join("looks")
}

fn file_in(dir: &Path, id: &str) -> Result<PathBuf> {
    if !valid_id(id) {
        bail!("{id:?} isn't a look id");
    }
    Ok(dir.join(format!("{id}.toml")))
}

/// A Look file's text; one larger than a Look can be (`MAX_FILE_BYTES`) is
/// never read in full.
fn read_look(path: &Path) -> Option<String> {
    crate::store::read_to_string_capped(path, MAX_FILE_BYTES as u64).ok()
}

/// The ids in use in `dir`: every Look file's name, also of one this version
/// can't read, which a new Look must not replace, and the ids Looks had
/// before ([`tidy_in`]), which a profile or a command may still name.
fn taken_ids_in(dir: &Path) -> Vec<String> {
    let entries = std::fs::read_dir(dir).into_iter().flatten().flatten();
    let paths = entries.map(|e| e.path()).filter(|p| p.extension().is_some_and(|x| x == "toml"));
    let files = paths.filter_map(|p| Some(p.file_stem()?.to_str()?.to_string()));
    files.chain(tidy::old_ids_in(dir)).collect()
}

/// [`taken_ids_in`] the folder of your Looks (for [`unique_id`]).
pub fn taken_ids() -> Vec<String> {
    taken_ids_in(&looks_dir())
}

/// Every Look in `dir` (unreadable or invalid files are skipped), by name.
pub fn list_in(dir: &Path) -> Vec<UserLook> {
    let Ok(entries) = std::fs::read_dir(dir) else {
        return Vec::new();
    };
    let mut out: Vec<UserLook> = entries
        .flatten()
        .map(|e| e.path())
        .filter(|p| p.extension().is_some_and(|x| x == "toml"))
        .take(MAX_LOOKS)
        .filter_map(|p| {
            let text = read_look(&p)?;
            match parse_arranged(&text, || arranged_rtl(dir)) {
                Ok(l) if p.file_stem().is_some_and(|s| s == l.id.as_str()) => Some(l),
                Ok(_) => None,
                Err(err) => {
                    tracing::warn!("looks: skipping {}: {err:#}", p.display());
                    None
                }
            }
        })
        .collect();
    out.sort_by_key(|a| a.name.to_lowercase());
    out
}

/// The Look `id` in `dir`, also by an id it had before ([`tidy_in`]).
pub fn find_in(dir: &Path, id: &str) -> Option<UserLook> {
    read_in(dir, id).or_else(|| read_in(dir, &tidy::current_id_in(dir, id)?))
}

fn read_in(dir: &Path, id: &str) -> Option<UserLook> {
    let text = read_look(&file_in(dir, id).ok()?)?;
    parse_arranged(&text, || arranged_rtl(dir)).ok().filter(|l| l.id == id)
}

pub fn save_in(dir: &Path, look: &UserLook) -> Result<PathBuf> {
    let path = file_in(dir, &look.id)?;
    if looks::find(&look.id).is_some() {
        bail!("{} is a built-in look", look.id);
    }
    crate::write_atomic(&path, look.to_text()?.as_bytes())?;
    Ok(path)
}

pub fn delete_in(dir: &Path, id: &str) -> Result<()> {
    let path = file_in(dir, id)?;
    std::fs::remove_file(&path).with_context(|| format!("removing {}", path.display()))
}

pub fn list() -> Vec<UserLook> {
    list_in(&looks_dir())
}

/// The Look `id`, also by an id it had before ([`tidy_in`]).
pub fn find(id: &str) -> Option<UserLook> {
    find_in(&looks_dir(), id)
}

/// The id `id` has now, when [`tidy_in`] gave that Look another one.
pub(crate) fn renamed(id: &str) -> Option<String> {
    let dir = looks_dir();
    if looks::find(id).is_some() || !valid_id(id) || file_in(&dir, id).ok()?.exists() {
        return None;
    }
    tidy::current_id_in(&dir, id)
}

/// [`tidy_in`] the folder of your Looks.
pub fn tidy() -> Result<Vec<(String, String)>> {
    tidy_in(&looks_dir())
}

pub fn save(look: &UserLook) -> Result<PathBuf> {
    save_in(&looks_dir(), look)
}

/// Saves `look`, a new one, under an id of its own, made of its name.
pub fn save_new(look: &mut UserLook) -> Result<PathBuf> {
    save_new_in(&looks_dir(), look)
}

/// [`save_new`] into `dir`. The file is made before it is written: of two
/// saves at once, each gets its own.
fn save_new_in(dir: &Path, look: &mut UserLook) -> Result<PathBuf> {
    *look = save_made_in(dir, || UserLook { id: unique_id(&look.name, &taken_ids_in(dir)), ..look.clone() })?;
    file_in(dir, &look.id)
}

/// Saves the Look `make` gives, whose id is free as it is made, in a file of
/// its own: `make` is asked again when another save took the id meanwhile.
fn save_made_in(dir: &Path, make: impl Fn() -> UserLook) -> Result<UserLook> {
    std::fs::create_dir_all(dir).with_context(|| format!("creating {}", dir.display()))?;
    loop {
        let look = make();
        let path = file_in(dir, &look.id)?;
        match std::fs::OpenOptions::new().write(true).create_new(true).open(&path) {
            Ok(_) => {}
            // Taken since the list was read (which failing would never end).
            Err(err) if err.kind() == std::io::ErrorKind::AlreadyExists && taken_ids_in(dir).contains(&look.id) => continue,
            Err(err) => return Err(err).with_context(|| format!("creating {}", path.display())),
        }
        let saved = save_in(dir, &look);
        if saved.is_err() {
            let _ = std::fs::remove_file(&path);
        }
        return saved.map(|_| look);
    }
}

pub fn delete(id: &str) -> Result<()> {
    delete_in(&looks_dir(), id)
}

/// Imports `text` into `dir` (checked, given its own id): the saved Look.
pub fn import_in(dir: &Path, text: &str) -> Result<UserLook> {
    let look = parse(text)?;
    save_made_in(dir, || adopt(look.clone(), &list_in(dir), &taken_ids_in(dir)))
}

/// Renames `id` (its id, and so its file, stays).
pub fn rename_in(dir: &Path, id: &str, name: &str) -> Result<UserLook> {
    check_text("name", name, MAX_NAME_CHARS, false)?;
    let mut look = find_in(dir, id).with_context(|| format!("no look {id:?}"))?;
    look.name = name.trim().to_string();
    save_in(dir, &look)?;
    Ok(look)
}

/// A copy of `id` under a new name and id.
pub fn duplicate_in(dir: &Path, id: &str) -> Result<UserLook> {
    let source = find_in(dir, id).with_context(|| format!("no look {id:?}"))?;
    let copy = UserLook {
        name: format!("{} copy", source.name),
        ..source
    };
    save_made_in(dir, || adopt(copy.clone(), &list_in(dir), &taken_ids_in(dir)))
}

/// The text to export for `id`: one of yours, or a built-in Look.
pub fn export_text_in(dir: &Path, id: &str, created: &str) -> Result<String> {
    match looks::find(id) {
        Some(l) => builtin_file(l, created).to_text(),
        None => find_in(dir, id)
            .with_context(|| format!("no look {id:?}"))?
            .to_text(),
    }
}

// ── Noticing customizations ─────────────────────────────────────────────

/// What changed since the active Look was applied.
#[derive(Clone, Debug, PartialEq)]
pub enum Customized {
    /// Nothing (or no Look is active).
    No,
    /// Nothing that matters, but the fingerprint moved (a newer version
    /// writes the same settings differently): store this one.
    Restamp(String),
    /// You changed what the Look owns: `delta` over the built-in `parent`.
    Changed {
        parent: &'static LookDef,
        delta: Delta,
    },
}

/// Compares `cfg` with its active Look (`active`: the user Look when one
/// is active). Cheap when nothing changed: one fingerprint.
pub fn customized(cfg: &ShellConfig, active: Option<&UserLook>) -> Customized {
    if cfg.looks.active.is_empty() {
        return Customized::No;
    }
    let print = owned_print(cfg);
    if print == cfg.looks.print {
        return Customized::No;
    }
    let parent = match active {
        Some(l) => l.parent(),
        None => looks::find(&cfg.looks.active),
    };
    let Some(parent) = parent else {
        return Customized::No;
    };
    let delta = delta_with_held(parent, cfg, active);
    let current = active.map(UserLook::delta).unwrap_or_default();
    let palette = active.is_none_or(|look| look.wallpaper_colors == wallpaper_palette(cfg));
    if palette && same_delta(&delta, &current) {
        Customized::Restamp(print)
    } else {
        Customized::Changed { parent, delta }
    }
}

/// Whether `cfg`'s palette comes from the wallpaper: a Look keeps that as a
/// flag ([`UserLook::wallpaper_colors`]), its delta doesn't hold it.
fn wallpaper_palette(cfg: &ShellConfig) -> bool {
    matches!(cfg.theme.source, mandara_theme::ThemeSource::Wallpaper { .. })
}

impl UserLook {
    /// Takes what you changed (`delta`, as `cfg` has it) into this Look.
    pub fn take(&mut self, delta: Delta, cfg: &ShellConfig) {
        self.set_delta(delta);
        self.wallpaper_colors = wallpaper_palette(cfg);
    }
}

/// Before another Look (or *Restore my look*) replaces the desktop, keeps
/// what you changed while this one was on, as Studio's watcher does after a
/// pause, so a quick switch, or one from the command line, never drops it.
/// A Look of yours takes the change itself; a built-in one is never
/// written, so a new Look of yours is made from it. Returns the Look saved,
/// if any.
pub fn keep_changes(cfg: &ShellConfig, created: &str) -> Result<Option<UserLook>> {
    keep_changes_in(&looks_dir(), cfg, created)
}

pub fn keep_changes_in(dir: &Path, cfg: &ShellConfig, created: &str) -> Result<Option<UserLook>> {
    let active = if looks::find(&cfg.looks.active).is_some() { None } else { find_in(dir, &cfg.looks.active) };
    let Customized::Changed { parent, delta } = customized(cfg, active.as_ref()) else {
        return Ok(None);
    };
    let look = match active {
        Some(mut look) => {
            look.take(delta, cfg);
            look
        }
        None if delta.is_empty() => return Ok(None),
        None => {
            let names: Vec<String> = list_in(dir).into_iter().map(|l| l.name).collect();
            let mut look = UserLook::child(parent, Delta::default(), &names, created);
            look.take(delta, cfg);
            look.id = unique_id(&look.name, &taken_ids_in(dir));
            look
        }
    };
    save_in(dir, &look)?;
    Ok(Some(look))
}

/// Deltas equal up to widget ids (a re-applied Look numbers them afresh).
fn same_delta(a: &Delta, b: &Delta) -> bool {
    let prints = |w: &Option<Vec<DesktopWidget>>| {
        w.as_ref()
            .map(|w| w.iter().map(looks::widget_print).collect::<Vec<_>>())
    };
    a.settings == b.settings && a.unset == b.unset && (a.whole_desktop, a.kept) == (b.whole_desktop, b.kept) && prints(&a.widgets) == prints(&b.widgets)
}

#[cfg(test)]
mod tests;
