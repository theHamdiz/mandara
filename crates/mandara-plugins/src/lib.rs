//! Mandara plugin runtime.
//!
//! * [`plugin`] — manifests, the registry, bar/panel instances and the panel
//!   choreography context.
//! * [`lifecycle`] — switching plugins on / off, removing and restoring
//!   built-ins, and the [`lifecycle::ESSENTIAL`] core that refuses both.
//! * [`vet`] — the compliance check community plugins pass before they
//!   install (broken, malicious or placeholder releases are flagged).
//! * [`command`] — structured, self-documenting commands: every shell action
//!   is reachable as `mandara msg <path> <args>` with JSON results.

pub mod authoring;
#[cfg(feature = "gpui")]
pub mod command;
pub mod extension;
pub mod guard;
#[cfg(feature = "gpui")]
pub mod lifecycle;
pub mod live_wallpaper;
pub mod manifest;
#[cfg(feature = "gpui")]
pub mod plugin;
#[cfg(feature = "gpui")]
pub mod vet;
pub mod wasm;

pub use guard::{guard, install_panic_hook};
#[cfg(feature = "gpui")]
pub use command::{ArgKind, ArgSpec, Args, CommandGate, CommandRegistry, CommandSpec, Output};
pub use manifest::{
    ManifestSetting, ManifestText, ManifestWidget, SettingChoice, SettingKind, PluginManifest, PluginOrigin, Zone, split_settings, split_widgets, valid_settings,
};
#[cfg(feature = "gpui")]
pub use plugin::{
    CardRelease, ClickHandler, DesktopWidgetStyle, DesktopWidgetType, MakeWidgets, PanelCx, PanelSpec, PluginFactory, PluginInstance, PluginRegistry, Reveal, WeakPanelCx, discover_third_party,
};
