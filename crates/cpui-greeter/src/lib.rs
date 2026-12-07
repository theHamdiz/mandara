//! CPUI slice of Mandara Login.
//!
//! Demo mode only: no greetd IPC, no PAM, no session start, no power actions.

pub mod app;
pub mod greetd;
pub mod theme;

pub use app::{GreeterApp, User};
