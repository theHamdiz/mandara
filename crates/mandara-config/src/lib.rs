//! Mandara configuration: the TOML schema, the reactive [`ConfigStore`] with
//! its file watcher, and XDG [`paths`].

pub mod admin;
pub mod alerts;
pub mod app_themes;
pub mod apps;
pub mod auth_design;
pub mod bar_display;
pub mod bar_items;
pub mod bar_menu;
pub mod bar_styles;
pub mod bar_widgets;
pub mod bars;
pub mod components;
pub mod compositor;
pub mod compositor_theme;
pub mod conflicts;
pub mod connectivity;
pub mod desktop;
pub mod desktop_cards;
pub mod desktop_menu;
pub mod desktop_widgets;
pub mod dock;
pub mod doctor;
pub mod equalizer;
pub mod floating;
pub mod grain;
pub mod hover_panels;
pub mod input;
pub mod jay;
pub mod keybinds;
pub mod kwin;
pub mod login_layout;
pub mod looks;
pub mod mango_keys;
pub mod motion;
pub mod open;
pub mod outputs;
pub mod patch;
pub mod paths;
pub mod pinnacle;
mod plugin_grants;
pub mod plugin_switches;
pub mod power;
pub mod preauth;
pub mod profiles;
pub mod recorder;
mod regular;
pub mod salvage;
pub mod schema;
pub mod side_bars;
pub mod side_edges;
pub mod sidebar;
pub mod stash;
pub mod store;
pub mod studio;
pub mod surfaces;
pub mod taskbar;
pub mod upgrade;
pub mod user_looks;
pub mod wallgen;
pub mod widget_kinds;
pub mod widget_settings;
pub mod widget_style;
pub mod widget_text;
pub mod window_motion;
pub mod workflow;

#[cfg(test)]
mod river_check;
#[cfg(test)]
mod validator_tests;

pub use motion::MotionConfig;
pub use plugin_grants::reconcile as keep_grant_generations;
pub use schema::*;
pub use store::{ConfigStore, ConfigWatcher, ReloadOutcome, Repaired, write_atomic};
pub mod agent;
