//! Plugin manifests, instances and the registry.
//!
//! A plugin contributes any of: a bar item (an `AnyView` rendered inside a
//! host-drawn chip), a panel (an `AnyView` the host morphs out of that chip),
//! and documented [`CommandSpec`]s. Shipped plugins are compiled in and
//! enabled by default (a few are opt-in, see [`PluginManifest::opt_in`]);
//! third-party plugins are discovered from
//! `~/.config/mandara/plugins/<id>/plugin.toml`.

use std::cell::Cell;
use std::path::PathBuf;
use std::rc::{Rc, Weak};

use gpui::{AnyView, App, Global, Pixels, Size, Window};
use serde::{Deserialize, Serialize};

use crate::command::{CommandRegistry, CommandSpec};

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "kebab-case")]
pub enum PluginOrigin {
    /// Shipped with Mandara.
    Builtin,
    /// Installed by the user from a directory.
    ThirdParty { path: PathBuf },
}

/// Default bar zone for a plugin's bar item.
#[derive(Copy, Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum Zone {
    Left,
    Center,
    Right,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct PluginManifest {
    pub id: String,
    pub name: String,
    pub description: String,
    pub author: String,
    pub version: String,
    pub origin: PluginOrigin,
    pub enabled_by_default: bool,
    /// Where the bar item goes unless the user places it elsewhere.
    pub zone: Option<Zone>,
    /// Third-party name / description per language code (`[i18n.ar]` in
    /// plugin.toml). Built-in plugins are translated by Mandara's catalogs.
    #[serde(default)]
    pub translations: std::collections::BTreeMap<String, ManifestText>,
    /// Third-party permissions from plugin.toml (`commands`).
    #[serde(default)]
    pub permissions: Vec<String>,
    /// Third-party project page.
    #[serde(default)]
    pub homepage: String,
    /// Third-party source code (plugin.toml `repository`).
    #[serde(default)]
    pub repository: String,
    /// Third-party issue tracker or support page (plugin.toml `support`).
    #[serde(default)]
    pub support: String,
    /// Third-party settings declared with `[[settings]]` (stored in
    /// `[plugins.settings.<id>]`, read with `host::setting`).
    #[serde(default)]
    pub settings: Vec<ManifestSetting>,
}

/// Control type of a [`ManifestSetting`].
#[derive(Copy, Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum SettingKind {
    /// On / off switch.
    #[default]
    Bool,
    /// A number: a slider with `min` and `max`, otherwise a text field.
    Number,
    /// Free text.
    Text,
    /// One of `choices`.
    Choice,
}

/// One option of a choice setting: `"north"` or `{ value = "north", label = "Northern" }`.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(untagged)]
pub enum SettingChoice {
    Plain(String),
    Labeled { value: String, label: String },
}

impl SettingChoice {
    pub fn value(&self) -> &str {
        match self {
            SettingChoice::Plain(v) | SettingChoice::Labeled { value: v, .. } => v,
        }
    }

    pub fn label(&self) -> &str {
        match self {
            SettingChoice::Plain(v) => v,
            SettingChoice::Labeled { label, .. } => label,
        }
    }
}

/// A setting a third-party plugin declares in plugin.toml:
///
/// ```toml
/// [[settings]]
/// key = "hemisphere"
/// type = "choice"
/// label = "Hemisphere"
/// help = "Which side of the moon is lit"
/// default = "north"
/// choices = [{ value = "north", label = "Northern" }, { value = "south", label = "Southern" }]
/// ```
///
/// Studio renders it in the plugin's settings modal and stores the value in
/// `[plugins.settings.<id>]`, where the plugin reads it with
/// `host::setting(key)`.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct ManifestSetting {
    pub key: String,
    #[serde(rename = "type", default)]
    pub kind: SettingKind,
    /// Shown in Studio (falls back to the key); translated through the
    /// plugin's `locales/` catalog.
    #[serde(default)]
    pub label: String,
    #[serde(default)]
    pub help: String,
    #[serde(default)]
    pub default: Option<toml::Value>,
    #[serde(default)]
    pub min: Option<f64>,
    #[serde(default)]
    pub max: Option<f64>,
    #[serde(default)]
    pub step: Option<f64>,
    /// Number suffix, e.g. `" min"`.
    #[serde(default)]
    pub unit: String,
    #[serde(default)]
    pub choices: Vec<SettingChoice>,
}

/// Longest accepted setting key.
const MAX_SETTING_KEY: usize = 64;

impl ManifestSetting {
    /// Why this declaration can't be shown, if it can't.
    pub fn validate(&self) -> Result<(), String> {
        let key_ok = !self.key.is_empty() && self.key.len() <= MAX_SETTING_KEY && self.key.chars().all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || c == '_' || c == '-');
        if !key_ok {
            return Err(format!("setting key `{}` must be lowercase letters, digits, - or _", self.key));
        }
        if self.kind == SettingKind::Choice && self.choices.is_empty() {
            return Err(format!("choice setting `{}` has no choices", self.key));
        }
        if let (Some(min), Some(max)) = (self.min, self.max)
            && min >= max
        {
            return Err(format!("setting `{}`: min must be below max", self.key));
        }
        if self.step.is_some_and(|s| s <= 0.0) {
            return Err(format!("setting `{}`: step must be positive", self.key));
        }
        let typed = match (&self.default, self.kind) {
            (None, _) => true,
            (Some(toml::Value::Boolean(_)), SettingKind::Bool) => true,
            (Some(toml::Value::Integer(_) | toml::Value::Float(_)), SettingKind::Number) => true,
            (Some(toml::Value::String(_)), SettingKind::Text) => true,
            (Some(toml::Value::String(v)), SettingKind::Choice) => self.choices.iter().any(|c| c.value() == v),
            _ => false,
        };
        if !typed {
            return Err(format!("setting `{}`: default doesn't match its type", self.key));
        }
        Ok(())
    }

    /// The value used until the user changes it.
    pub fn default_json(&self) -> serde_json::Value {
        if let Some(v) = self.default.as_ref().and_then(|v| serde_json::to_value(v).ok()) {
            return v;
        }
        match self.kind {
            SettingKind::Bool => serde_json::Value::Bool(false),
            SettingKind::Number => serde_json::Value::from(self.min.unwrap_or(0.0)),
            SettingKind::Text => serde_json::Value::String(String::new()),
            SettingKind::Choice => serde_json::Value::String(self.choices.first().map(|c| c.value().to_string()).unwrap_or_default()),
        }
    }
}

/// A desktop widget a third-party plugin offers, declared in plugin.toml
/// and drawn by its `render` export with a desktop context:
///
/// ```toml
/// [[widgets]]
/// id = "moon"
/// name = "Moon tonight"
/// description = "Tonight's phase, large"
/// icon = "moon"
/// width = 280
/// height = 200
/// ```
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct ManifestWidget {
    /// Unique within the plugin: lowercase letters, digits and `-`.
    pub id: String,
    /// Translated through the plugin's `locales/` catalog.
    pub name: String,
    #[serde(default)]
    pub description: String,
    /// A bundled Mandara icon.
    #[serde(default = "default_widget_icon")]
    pub icon: String,
    /// Logical px at scale 1 (the person can resize it).
    #[serde(default = "default_widget_width")]
    pub width: f32,
    #[serde(default = "default_widget_height")]
    pub height: f32,
}

fn default_widget_icon() -> String {
    "package".into()
}

fn default_widget_width() -> f32 {
    mandara_config::desktop_cards::defaults::PLUGIN_CARD_WIDTH_PX
}

fn default_widget_height() -> f32 {
    mandara_config::desktop_cards::defaults::PLUGIN_CARD_HEIGHT_PX
}

/// Splits widget declarations into the valid ones (at most
/// [`crate::wasm::MAX_DESKTOP_WIDGETS`]) and why the others are skipped.
pub fn split_widgets(widgets: Vec<ManifestWidget>) -> (Vec<ManifestWidget>, Vec<String>) {
    let (mut valid, mut problems): (Vec<ManifestWidget>, Vec<String>) = (Vec::new(), Vec::new());
    for w in widgets {
        if !crate::wasm::valid_widget_id(&w.id) {
            problems.push(format!("widget id `{}` must be lowercase letters, digits or -", w.id));
        } else if valid.iter().any(|v| v.id == w.id) {
            problems.push(format!("duplicate widget `{}` ignored", w.id));
        } else if valid.len() >= crate::wasm::MAX_DESKTOP_WIDGETS {
            problems.push(format!("widget `{}` ignored: at most {} widgets", w.id, crate::wasm::MAX_DESKTOP_WIDGETS));
        } else if w.name.trim().is_empty() {
            problems.push(format!("widget `{}` has no name", w.id));
        } else {
            valid.push(w);
        }
    }
    (valid, problems)
}

/// Splits declarations into the valid ones and why the others are skipped
/// (invalid, or a duplicate key).
pub fn split_settings(settings: Vec<ManifestSetting>) -> (Vec<ManifestSetting>, Vec<String>) {
    let mut seen = std::collections::BTreeSet::new();
    let (mut valid, mut problems) = (Vec::new(), Vec::new());
    for s in settings {
        match s.validate() {
            Ok(()) if seen.insert(s.key.clone()) => valid.push(s),
            Ok(()) => problems.push(format!("duplicate setting `{}` ignored", s.key)),
            Err(e) => problems.push(e),
        }
    }
    (valid, problems)
}

/// Keeps the valid declarations, reporting the others.
pub fn valid_settings(plugin: &str, settings: Vec<ManifestSetting>) -> Vec<ManifestSetting> {
    let (valid, problems) = split_settings(settings);
    for p in problems {
        tracing::warn!("plugin `{plugin}`: {p}");
    }
    valid
}

/// A plugin's name and description in one language.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct ManifestText {
    #[serde(default)]
    pub name: String,
    #[serde(default)]
    pub description: String,
}

impl PluginManifest {
    /// Shipped, but off until the user enables it (e.g. faith-specific
    /// plugins such as prayer times).
    pub fn opt_in(mut self) -> Self {
        self.enabled_by_default = false;
        self
    }

    pub fn builtin(id: &str, name: &str, description: &str, zone: Option<Zone>) -> Self {
        Self {
            id: id.into(),
            name: name.into(),
            description: description.into(),
            author: "Mandara".into(),
            version: mandara_version::version().into(),
            origin: PluginOrigin::Builtin,
            enabled_by_default: true,
            zone,
            translations: Default::default(),
            permissions: Vec::new(),
            homepage: String::new(),
            repository: String::new(),
            support: String::new(),
            settings: Vec::new(),
        }
    }

    /// A third-party plugin's source code link ("Source code"), from
    /// `repository` or a GitHub `homepage`.
    pub fn source_url(&self) -> Option<String> {
        crate::extension::source_url(&self.repository, &self.homepage)
    }

    /// Where to report a problem ("Report an issue"): `support`, else the
    /// GitHub repository's issues.
    pub fn issues_url(&self) -> Option<String> {
        crate::extension::issues_url(&self.support, &self.repository, &self.homepage)
    }

    /// The name in the interface language (English fallback).
    pub fn display_name(&self) -> String {
        let lang = mandara_i18n::language();
        match self.origin {
            PluginOrigin::Builtin => mandara_i18n::tr(&self.name),
            PluginOrigin::ThirdParty { .. } => self.translations.get(lang.code()).map(|t| t.name.clone()).filter(|n| !n.is_empty()).unwrap_or_else(|| self.name.clone()),
        }
    }

    /// The description in the interface language (English fallback).
    pub fn display_description(&self) -> String {
        let lang = mandara_i18n::language();
        match self.origin {
            PluginOrigin::Builtin => mandara_i18n::tr(&self.description),
            PluginOrigin::ThirdParty { .. } => self.translations.get(lang.code()).map(|t| t.description.clone()).filter(|n| !n.is_empty()).unwrap_or_else(|| self.description.clone()),
        }
    }

    pub fn disabled_by_default(mut self) -> Self {
        self.enabled_by_default = false;
        self
    }
}

/// Per-surface context shared from the host to a plugin: the output it
/// lives on and the live morph progress of its panel.
#[derive(Clone, Default)]
pub struct PanelCx {
    progress: Rc<Cell<f32>>,
    /// Times the panel has started opening ([`Self::opening`]).
    openings: Rc<Cell<u32>>,
    /// What the panel paints over the host's surface ([`Self::set_ground`]).
    ground: Rc<Cell<Option<[gpui::Hsla; 2]>>>,
    monitor: Rc<str>,
    /// Built for a sidebar card ([`Self::is_card`]).
    card: bool,
}

/// Observes a panel without keeping a discarded host context alive.
#[derive(Clone, Default)]
pub struct WeakPanelCx(Weak<Cell<f32>>);

impl WeakPanelCx {
    /// `None` means the host and its views have released this panel.
    pub fn progress(&self) -> Option<f32> { self.0.upgrade().map(|progress| progress.get()) }

    /// Clones observe the same surface; a fork observes a different panel.
    pub fn same_surface(&self, other: &Self) -> bool { self.0.ptr_eq(&other.0) }
}

/// Per-element reveal parameters for staggered panel entrances.
#[derive(Copy, Clone, Debug, PartialEq)]
pub struct Reveal {
    pub opacity: f32,
    /// Vertical offset in pixels (slides up into place).
    pub offset: f32,
}

impl PanelCx {
    /// Observe host lifetime without retaining its progress cell.
    pub fn downgrade(&self) -> WeakPanelCx { WeakPanelCx(Rc::downgrade(&self.progress)) }

    pub fn new() -> Self {
        Self::default()
    }

    /// Context for a surface on output `monitor` (compositor output name).
    pub fn for_monitor(monitor: &str) -> Self {
        Self { progress: Rc::default(), openings: Rc::default(), ground: Rc::default(), monitor: Rc::from(monitor), card: false }
    }

    /// Compositor output name of the surface (empty if unknown).
    pub fn monitor(&self) -> &str {
        &self.monitor
    }

    /// A fresh progress cell on the same monitor (one per panel).
    pub fn fork(&self) -> Self {
        Self { progress: Rc::default(), openings: Rc::default(), ground: Rc::default(), monitor: self.monitor.clone(), card: false }
    }

    /// A context for building a sidebar card on the same monitor. The host
    /// keeps only the instance's `sidebar` view (built each time the
    /// sidebar opens, dropped when it closes), so a plugin may skip the
    /// bar item, the panel and their background work.
    pub fn for_card(&self) -> Self {
        Self { progress: Rc::default(), openings: Rc::default(), ground: Rc::default(), monitor: self.monitor.clone(), card: true }
    }

    /// Whether this build is for a sidebar card only ([`Self::for_card`]).
    pub fn is_card(&self) -> bool {
        self.card
    }

    /// What a panel that colours its whole surface puts along its top and
    /// bottom edge, over the host's own: what the host attaches there (the
    /// panel's button tab) is made of the same. `None` is the plain surface.
    pub fn set_ground(&self, ground: Option<[gpui::Hsla; 2]>) {
        self.ground.set(ground);
    }

    /// The last [`Self::set_ground`].
    pub fn ground(&self) -> Option<[gpui::Hsla; 2]> {
        self.ground.get()
    }

    /// Morph progress of the panel, `0` (collapsed) to `1` (open).
    pub fn progress(&self) -> f32 {
        self.progress.get()
    }

    /// Host-side setter, called every frame (also while the panel's
    /// content is not drawn, so a close is seen even when it snaps shut).
    pub fn set_progress(&self, progress: f32) {
        let progress = progress.clamp(0.0, 1.0);
        if self.progress.replace(progress) <= 0.0 && progress > 0.0 {
            self.openings.set(self.openings.get().wrapping_add(1));
        }
    }

    /// Which opening of the panel this is: it changes each time the panel
    /// starts opening from closed, so a view can act once per opening
    /// (take the keyboard) without seeing the close.
    pub fn opening(&self) -> u32 {
        self.openings.get()
    }

    /// Staggered entrance for the `index`-th block of a panel: each block
    /// starts a little later than the previous one (capped so deep lists
    /// still begin promptly), slides up 10px with a smoothstep ease, and is
    /// always fully revealed once the morph completes.
    pub fn reveal(&self, index: usize) -> Reveal {
        let start = (0.3 + index as f32 * 0.05).min(0.7);
        let t = ((self.progress() - start) / (1.0 - start)).clamp(0.0, 1.0);
        let eased = t * t * (3.0 - 2.0 * t);
        Reveal { opacity: eased, offset: (1.0 - eased) * 10.0 }
    }
}

/// A panel contributed by a plugin.
pub struct PanelSpec {
    pub view: AnyView,
    /// Desired panel size; plugins may change it at any time (e.g. a Wi-Fi
    /// list growing) and the host springs to the new size.
    pub size: Rc<Cell<Size<Pixels>>>,
}

pub type ClickHandler = Rc<dyn Fn(&mut Window, &mut App)>;

/// What a plugin instantiates for one bar surface.
pub struct PluginInstance {
    pub bar: Option<AnyView>,
    pub panel: Option<PanelSpec>,
    /// A card for the left sidebar drawer.
    pub sidebar: Option<AnyView>,
    /// Primary click when the plugin has no panel.
    pub on_click: Option<ClickHandler>,
    /// Right-click quick action (mute, toggle radio, play/pause, …).
    pub on_secondary_click: Option<ClickHandler>,
}

pub type BuildFn = Rc<dyn Fn(&mut Window, &mut App, PanelCx) -> PluginInstance>;

/// How a plugin's sidebar card gives its memory back when the sidebar
/// closes. The sidebar drops every card's views then (and builds them again
/// when it opens); this says what else a card leaves behind. Every plugin
/// with a sidebar card declares one ([`PluginRegistry::sidebar_card`]).
#[derive(Clone)]
pub enum CardRelease {
    /// Everything the card holds lives in its views and goes with them.
    Views,
    /// The card also fills data outside its views (rows, pictures, a
    /// model) that only it uses: this frees it once the views are gone,
    /// keeping whatever the plugin's other surfaces still show.
    Shared(Rc<dyn Fn(&mut App)>),
}

impl CardRelease {
    /// [`Self::Shared`] with `release`.
    pub fn shared(release: impl Fn(&mut App) + 'static) -> Self {
        Self::Shared(Rc::new(release))
    }
}

impl std::fmt::Debug for CardRelease {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(match self {
            Self::Views => "Views",
            Self::Shared(_) => "Shared",
        })
    }
}

pub struct PluginFactory {
    pub manifest: PluginManifest,
    pub build: BuildFn,
    /// Bumped each time this plugin is (re)registered, so hosts can tell a
    /// hot-reloaded plugin from the instance they already hold.
    pub generation: u64,
    /// How its sidebar card releases its memory (`None`: not declared).
    pub card: Option<CardRelease>,
}

impl PluginInstance {
    pub fn empty() -> Self {
        Self { bar: None, panel: None, sidebar: None, on_click: None, on_secondary_click: None }
    }
}

/// Makes the widgets a [`DesktopWidgetType`] adds.
pub type MakeWidgets = Rc<dyn Fn() -> Vec<mandara_config::desktop_widgets::DesktopWidget>>;

/// One look of a widget family ([`DesktopWidgetType::styles`]).
#[derive(Clone)]
pub struct DesktopWidgetStyle {
    /// Unique within the plugin, kinds' ids included (`cookie`).
    pub id: String,
    /// English, translated like the kind's name.
    pub name: String,
    /// The widgets it adds.
    pub make: MakeWidgets,
}

impl DesktopWidgetStyle {
    pub fn new(id: &str, name: &str, make: impl Fn() -> Vec<mandara_config::desktop_widgets::DesktopWidget> + 'static) -> Self {
        Self { id: id.into(), name: name.into(), make: Rc::new(make) }
    }
}

/// A kind of desktop widget a plugin offers: an entry of Studio's gallery
/// and (with `menu`) of the desktop's Add widget menu.
#[derive(Clone)]
pub struct DesktopWidgetType {
    /// The plugin that provides it.
    pub plugin: String,
    /// Unique within the plugin (`analog`, `gauges`).
    pub id: String,
    /// English, translated with the catalogs for built-ins (a third-party
    /// plugin's own words otherwise).
    pub name: String,
    pub description: String,
    /// A bundled Mandara icon.
    pub icon: String,
    /// Listed in the desktop's Add widget menu (the gallery lists them all).
    pub menu: bool,
    /// The widgets it adds (usually one), each placed by the caller.
    pub make: MakeWidgets,
    /// A family's looks, the first one what `make` adds (empty: one look).
    /// Each is also reachable by its own id (`plugin/style`), so the ids of
    /// kinds folded into a family keep working.
    pub styles: Vec<DesktopWidgetStyle>,
}

impl DesktopWidgetType {
    pub fn new(plugin: &str, id: &str, name: &str, description: &str, icon: &str, make: impl Fn() -> Vec<mandara_config::desktop_widgets::DesktopWidget> + 'static) -> Self {
        Self { plugin: plugin.into(), id: id.into(), name: name.into(), description: description.into(), icon: icon.into(), menu: false, make: Rc::new(make), styles: Vec::new() }
    }

    /// A family of looks: one gallery entry that adds the first of
    /// `styles`; a placed widget can switch to any of them.
    pub fn family(plugin: &str, id: &str, name: &str, description: &str, icon: &str, styles: Vec<DesktopWidgetStyle>) -> Self {
        let make = styles.first().map_or_else(|| -> MakeWidgets { Rc::new(Vec::new) }, |s| s.make.clone());
        Self { plugin: plugin.into(), id: id.into(), name: name.into(), description: description.into(), icon: icon.into(), menu: false, make, styles }
    }

    /// Also in the desktop's Add widget menu.
    pub fn in_menu(mut self) -> Self {
        self.menu = true;
        self
    }

    /// `plugin/id`, unique in the registry.
    pub fn key(&self) -> String {
        format!("{}/{}", self.plugin, self.id)
    }
}

impl std::fmt::Debug for DesktopWidgetType {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("DesktopWidgetType").field("plugin", &self.plugin).field("id", &self.id).field("name", &self.name).finish_non_exhaustive()
    }
}

/// Registry of every known plugin and the command catalog they contribute.
#[derive(Default)]
pub struct PluginRegistry {
    factories: Vec<PluginFactory>,
    /// Each plugin id's position in `factories`, rebuilt on (un)registration
    /// so lookups by id don't scan every plugin on every frame.
    by_id: std::collections::HashMap<Box<str>, usize>,
    pub commands: CommandRegistry,
    /// Bumped on every (re)registration or removal.
    pub generation: u64,
    /// Desktop widget kinds the plugins offer, in registration order.
    widgets: Vec<DesktopWidgetType>,
    /// The user's own bar items ([`Self::set_own_item`]).
    own: Vec<PluginFactory>,
}

impl Global for PluginRegistry {}

impl PluginRegistry {
    /// Registers a plugin with its bar/panel builder.
    pub fn register(
        &mut self,
        manifest: PluginManifest,
        build: impl Fn(&mut Window, &mut App, PanelCx) -> PluginInstance + 'static,
    ) {
        self.factories.retain(|f| f.manifest.id != manifest.id);
        // A plugin registered again offers its desktop widgets anew.
        self.widgets.retain(|w| w.plugin != manifest.id);
        self.generation += 1;
        self.factories.push(PluginFactory { manifest, build: Rc::new(build), generation: self.generation, card: None });
        self.reindex();
    }

    /// Rebuilds the id index after `factories` changed.
    fn reindex(&mut self) {
        self.by_id.clear();
        self.by_id.extend(self.factories.iter().enumerate().map(|(i, f)| (f.manifest.id.as_str().into(), i)));
    }

    /// Declares how plugin `id`'s sidebar card releases its memory (call
    /// after [`Self::register`], which starts undeclared). Unknown ids are
    /// ignored.
    pub fn sidebar_card(&mut self, id: &str, release: CardRelease) {
        if let Some(&i) = self.by_id.get(id) {
            self.factories[i].card = Some(release);
        }
    }

    /// Adds or replaces a bar item of the user's own. It is placed, looked up
    /// and built by id like a plugin, but [`Self::manifests`] leaves it out:
    /// it is no plugin to list, switch or remove. A plugin with the same id
    /// wins.
    pub fn set_own_item(
        &mut self,
        manifest: PluginManifest,
        build: impl Fn(&mut Window, &mut App, PanelCx) -> PluginInstance + 'static,
    ) {
        self.generation += 1;
        let item = PluginFactory { manifest, build: Rc::new(build), generation: self.generation, card: None };
        match self.own.iter_mut().find(|f| f.manifest.id == item.manifest.id) {
            Some(before) => *before = item,
            None => self.own.push(item),
        }
    }

    /// Takes one of the user's own bar items away.
    pub fn remove_own_item(&mut self, id: &str) {
        let before = self.own.len();
        self.own.retain(|f| f.manifest.id != id);
        if self.own.len() != before {
            self.generation += 1;
        }
    }

    /// Everything a bar can hold: the plugins, then the user's own items.
    pub fn placeable(&self) -> impl Iterator<Item = &PluginManifest> {
        self.manifests().chain(self.own.iter().map(|f| &f.manifest).filter(|m| !self.by_id.contains_key(m.id.as_str())))
    }

    /// Whether `id` is one of the user's own bar items.
    pub fn is_own_item(&self, id: &str) -> bool {
        !self.by_id.contains_key(id) && self.own.iter().any(|f| f.manifest.id == id)
    }

    /// Removes a plugin (hot unload) and the desktop widgets it offered.
    /// Returns whether it existed.
    pub fn unregister(&mut self, id: &str) -> bool {
        let before = self.factories.len();
        self.factories.retain(|f| f.manifest.id != id);
        self.widgets.retain(|w| w.plugin != id);
        let removed = self.factories.len() != before;
        if removed {
            self.generation += 1;
            self.reindex();
        }
        removed
    }

    /// Adds a desktop widget kind (replacing one with the same key).
    pub fn desktop_widget(&mut self, kind: DesktopWidgetType) {
        let key = kind.key();
        self.widgets.retain(|w| w.key() != key);
        self.widgets.push(kind);
    }

    /// Every desktop widget kind, enabled plugins or not.
    pub fn desktop_widgets(&self) -> &[DesktopWidgetType] {
        &self.widgets
    }

    /// The desktop widget kinds of the plugins enabled under `config`.
    pub fn enabled_desktop_widgets<'a>(&'a self, config: &'a mandara_config::PluginsConfig) -> impl Iterator<Item = &'a DesktopWidgetType> {
        self.widgets.iter().filter(move |w| self.is_enabled(&w.plugin, config))
    }

    /// The desktop widget kind with `key` (`plugin/id`).
    pub fn desktop_widget_type(&self, key: &str) -> Option<&DesktopWidgetType> {
        // Compares the parts instead of formatting every widget's key.
        let (plugin, id) = key.split_once('/')?;
        self.widgets.iter().find(|w| w.plugin == plugin && w.id == id)
    }

    /// The widgets `key` adds: a kind (`plugin/id`), or one style of a
    /// family (`plugin/style`, e.g. the id of a kind folded into it).
    pub fn make_desktop_widgets(&self, key: &str) -> Option<Vec<mandara_config::desktop_widgets::DesktopWidget>> {
        if let Some(t) = self.desktop_widget_type(key) {
            return Some((t.make)());
        }
        let (plugin, id) = key.split_once('/')?;
        self.widgets.iter().filter(|w| w.plugin == plugin).flat_map(|w| &w.styles).find(|s| s.id == id).map(|s| (s.make)())
    }

    /// Registers a command contributed by `owner`.
    pub fn command(&mut self, owner: &str, spec: CommandSpec) {
        self.commands.register(owner, spec);
    }

    pub fn get(&self, id: &str) -> Option<&PluginFactory> {
        match self.by_id.get(id) {
            Some(&i) => Some(&self.factories[i]),
            None => self.own.iter().find(|f| f.manifest.id == id),
        }
    }

    /// The manifest of plugin `id`, without scanning the registry.
    pub fn manifest(&self, id: &str) -> Option<&PluginManifest> {
        self.get(id).map(|f| &f.manifest)
    }

    pub fn manifests(&self) -> impl Iterator<Item = &PluginManifest> {
        self.factories.iter().map(|f| &f.manifest)
    }

    /// Whether `id` is enabled under the user's config. Essential built-ins
    /// are always on; removed and disabled plugins are off; otherwise the
    /// manifest's default unless the user switched it on.
    pub fn is_enabled(&self, id: &str, config: &mandara_config::PluginsConfig) -> bool {
        match self.get(id) {
            Some(f) => {
                if f.manifest.origin == PluginOrigin::Builtin && crate::lifecycle::platform_reason(id).is_some() {
                    false
                } else if f.manifest.origin == PluginOrigin::Builtin && crate::lifecycle::essential_reason(id).is_some() {
                    true
                } else if config.is_removed(id) || config.disabled.iter().any(|d| d == id) {
                    false
                } else {
                    f.manifest.enabled_by_default || config.enabled.iter().any(|e| e == id)
                }
            }
            None => false,
        }
    }
}

/// Reads third-party manifests from `<dir>/<id>/plugin.toml`. Invalid
/// manifests are reported and skipped.
pub fn discover_third_party(dir: &std::path::Path) -> Vec<PluginManifest> {
    #[derive(Deserialize)]
    struct Raw {
        id: String,
        name: String,
        #[serde(default)]
        description: String,
        #[serde(default)]
        author: String,
        #[serde(default = "default_version")]
        version: String,
        #[serde(default)]
        zone: Option<Zone>,
        #[serde(default)]
    i18n: std::collections::BTreeMap<String, ManifestText>,
        #[serde(default)]
        permissions: Vec<String>,
        #[serde(default)]
        homepage: String,
        #[serde(default)]
        repository: String,
        #[serde(default)]
        support: String,
        #[serde(default)]
        settings: Vec<ManifestSetting>,
}
    fn default_version() -> String {
        "0.0.0".into()
    }
    let Ok(entries) = std::fs::read_dir(dir) else { return Vec::new() };
    let mut out: Vec<PluginManifest> = entries
        .flatten()
        .filter_map(|entry| {
            let path = entry.path().join("plugin.toml");
            let text = std::fs::read_to_string(&path).ok()?;
            match toml::from_str::<Raw>(&text) {
                Ok(raw) => Some(PluginManifest {
                    settings: valid_settings(&raw.id, raw.settings),
                    id: raw.id,
                    name: raw.name,
                    description: raw.description,
                    author: raw.author,
                    version: raw.version,
                    origin: PluginOrigin::ThirdParty { path: entry.path() },
                    enabled_by_default: false,
                    zone: raw.zone,
                    translations: raw.i18n,
                    permissions: raw.permissions,
                    homepage: raw.homepage,
                    repository: raw.repository,
                    support: raw.support,
                }),
                Err(err) => {
                    tracing::warn!("skipping plugin manifest {}: {err}", path.display());
                    None
                }
            }
        })
        .collect();
    out.sort_by(|a, b| a.id.cmp(&b.id));
    out
}

#[cfg(test)]
mod tests {
    #[test]
    fn each_opening_from_closed_counts_once() {
        let panel = super::PanelCx::for_monitor("demo");
        assert_eq!(panel.opening(), 0);
        for p in [0.2, 0.7, 1.0, 0.4] {
            panel.set_progress(p);
        }
        assert_eq!(panel.opening(), 1, "one opening, however many frames");
        // Snapped shut and open again without a frame in between.
        panel.set_progress(0.0);
        panel.set_progress(1.0);
        assert_eq!(panel.opening(), 2);
        panel.set_progress(0.0);
        panel.set_progress(0.0);
        assert_eq!(panel.opening(), 2, "closing is not an opening");
    }

    #[test]
    fn weak_panel_observers_release_replaced_hosts_and_keep_forks_distinct() {
        let panel = super::PanelCx::for_monitor("demo");
        panel.set_progress(1.0);
        let observer = panel.downgrade();
        let another = panel.clone();
        assert!(observer.same_surface(&another.downgrade()));
        assert!(!observer.same_surface(&panel.fork().downgrade()));
        drop(panel);
        assert_eq!(observer.progress(), Some(1.0));
        drop(another);
        assert_eq!(observer.progress(), None);
    }

    use super::*;

    #[test]
    fn unspecified_widget_icon_uses_a_neutral_package() {
        let widget: ManifestWidget = serde_json::from_value(serde_json::json!({"id": "weather", "name": "Weather"})).unwrap();
        assert_eq!(widget.icon, "package");
    }

    #[test]
    fn reveal_staggers_blocks() {
        let cx = PanelCx::new();
        cx.set_progress(0.5);
        let first = cx.reveal(0);
        let third = cx.reveal(2);
        assert!(first.opacity > third.opacity);
        assert!(first.offset < third.offset);
        cx.set_progress(1.0);
        assert_eq!(cx.reveal(0), Reveal { opacity: 1.0, offset: 0.0 });
        for i in [5, 12, 40] {
            assert_eq!(cx.reveal(i).opacity, 1.0, "item {i} must be fully visible at the end of the morph");
        }
        cx.set_progress(0.0);
        assert_eq!(cx.reveal(0).opacity, 0.0);
    }

    fn registry() -> PluginRegistry {
        let mut r = PluginRegistry::default();
        r.register(PluginManifest::builtin("weather", "Weather", "", Some(Zone::Right)), |_, _, _| PluginInstance::empty());
        r.register(PluginManifest::builtin("prayer-times", "Prayer times", "", Some(Zone::Right)).opt_in(), |_, _, _| PluginInstance::empty());
        r.register(PluginManifest::builtin("session", "Session", "", Some(Zone::Right)), |_, _, _| PluginInstance::empty());
        r
    }

    #[test]
    fn opt_in_plugins_stay_off_until_enabled() {
        let r = registry();
        let mut c = mandara_config::PluginsConfig::default();
        assert!(!r.is_enabled("prayer-times", &c), "off by default");
        c.enabled.push("prayer-times".into());
        assert!(r.is_enabled("prayer-times", &c), "an explicit enable keeps it");
        c.disabled.push("prayer-times".into());
        assert!(!r.is_enabled("prayer-times", &c), "a disable wins");
    }

    #[test]
    fn removed_plugins_are_off_and_essential_ones_always_on() {
        let r = registry();
        let mut c = mandara_config::PluginsConfig::default();
        assert!(r.is_enabled("weather", &c));
        c.removed.push("weather".into());
        c.enabled.push("weather".into());
        assert!(!r.is_enabled("weather", &c), "removed beats enabled");
        c.disabled.push("session".into());
        c.removed.push("session".into());
        assert!(r.is_enabled("session", &c), "essential plugins can't be switched off by hand edits either");
    }

    #[test]
    fn discovers_third_party_manifests() {
        let dir = std::env::temp_dir().join(format!("mandara-plugins-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(dir.join("weather")).unwrap();
        std::fs::write(dir.join("weather/plugin.toml"), "id = \"weather\"\nname = \"Weather\"\nzone = \"right\"\n").unwrap();
        std::fs::create_dir_all(dir.join("broken")).unwrap();
        std::fs::write(dir.join("broken/plugin.toml"), "nope = = 1").unwrap();
        let found = discover_third_party(&dir);
        assert_eq!(found.len(), 1);
        assert_eq!(found[0].id, "weather");
        assert_eq!(found[0].zone, Some(Zone::Right));
        assert!(!found[0].enabled_by_default);
        assert!(matches!(found[0].origin, PluginOrigin::ThirdParty { .. }));
        std::fs::remove_dir_all(&dir).unwrap();
    }
}
