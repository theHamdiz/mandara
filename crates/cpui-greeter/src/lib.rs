//! CPUI slice of Mandara Login.
//!
//! Demo mode only: no greetd IPC, no PAM, no session start, no power actions.

pub mod app;
pub mod cli;
pub mod config;
pub mod greetd;
pub mod handoff;
pub mod i18n;
pub mod install;
pub mod looks;
pub mod power;
pub mod sessions;
pub mod theme;
pub mod transport;
pub mod users;
pub mod vt;

pub use app::{GreeterApp, User};
