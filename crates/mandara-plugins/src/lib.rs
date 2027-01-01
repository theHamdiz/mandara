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
//! * [`asker`] — who asked for one, so that it doesn't run after they were
//!   told that it didn't answer.

pub mod asker;
pub mod authoring;
pub mod command;
pub mod extension;
pub mod guard;
pub mod lifecycle;
pub mod live_wallpaper;
pub mod plugin;
pub mod settings_scope;
pub mod shell_control;
pub mod vet;
pub mod wasm;

pub use guard::{guard, install_panic_hook};
pub use asker::Asker;
pub use command::{ArgKind, ArgSpec, Args, CommandGate, CommandRegistry, CommandSpec, Output, reply_value};
pub use plugin::{
    CardRelease, ClickHandler, DesktopWidgetStyle, DesktopWidgetType, MakeWidgets, ManifestSetting, ManifestText, ManifestWidget, SettingChoice, SettingKind, PanelCx, PanelSpec, PluginFactory, PluginInstance, PluginManifest, PluginOrigin, PluginRegistry,
    Reveal, WeakPanelCx, Zone, discover_third_party, split_settings, split_widgets, valid_settings,
};
