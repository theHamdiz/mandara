//! Application theme catalogs and their bounded rendering jobs.

pub mod apply;
pub mod approval;
pub mod bundle;
pub mod catalog;
mod compat;
mod compositor;
pub mod firefox;
mod file_io;
pub mod import;
pub mod jobs;
pub mod manifest;
pub mod paths;
mod post_action;
mod post_hooks;
pub(crate) mod preferences;
pub(crate) mod process;
pub mod worker;
