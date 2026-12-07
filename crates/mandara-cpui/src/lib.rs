#![forbid(unsafe_op_in_unsafe_fn)]

//! CPU-rendered Mandara Shell surfaces on the Wayland layer shell.
//!
//! This crate is deliberately independent of GPUI's event loop: CPUI frames are
//! built offscreen and their pixels are presented through `wl_shm` layer
//! surfaces.

pub mod app;
pub mod audio;
pub mod fonts;
pub mod ipc;
pub mod plugins;
pub mod spring;
pub mod surface;
pub mod text_input;
pub mod theme;

pub use theme::{color, theme, themes, themes_with};
