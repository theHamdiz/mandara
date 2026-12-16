//! Boot look's engine, run only in the `mandara-boot-look` companion
//! (`mandara_version::companions::BOOT_LOOK`): the shell and Studio link
//! none of it and start this program for each request
//! ([`mandara_services::boot::client`]).
//!
//! * [`detect`] — which bootloader this machine boots with (read-only).
//! * [`stage`] — pinned catalog downloads, imports and "Use my image",
//!   prepared in Mandara's cache with the safe pure-Rust [`archive`]
//!   readers, then [`theme`] checks.
//! * [`plan`] — the plan you approve, built from what was detected.
//! * [`helper`] — the root side (`mandara-boot-look admin`), run through
//!   pkexec from its root-owned copy: detects again, rebuilds the plan,
//!   refuses a changed one, backs up, runs the tools' own checkers and
//!   rolls back on failure; restores in one step.
//! * [`serve`] — one request from the shell.
//!
//! Each module re-exports the light types of its namesake in
//! `mandara_services::boot`, which both sides share.

pub mod archive;
pub mod detect;
pub mod edit;
pub mod helper;
pub mod image;
pub mod plan;
pub mod serve;
pub mod stage;
pub mod theme;
#[cfg(test)]
mod vm_tests;

pub use mandara_services::boot::{BACKUP_DIR, GRUB_IMAGE_NAME, INCOMING_DIR, INSTALLED_FILE, MARK, PREFIX, SPLASH_NAME, STATE_DIR, Sys, catalog, safe_relative, sha256_file, sha256_hex, valid_name};
