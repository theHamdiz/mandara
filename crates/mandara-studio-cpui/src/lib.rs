//! CPUI port of Mandara Studio — first vertical slice.
//!
//! Owns the theme bridge and a small app shell. The settings registry, plugin
//! store, translations and live IPC come with later slices; the seams for them
//! are [`preview::Preview`] and [`theme_bridge`].

pub mod app;
pub mod bidi;
pub mod config_model;
pub mod i18n;
pub mod plugin_catalog;
pub mod preview;
pub mod theme_bridge;
pub mod tokens;

pub use app::{Page, StudioApp};
