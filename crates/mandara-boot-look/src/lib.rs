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

/// The help, and the message for a call it doesn't understand, in your
/// language (`LANG`); command names and flags stay as they are typed.
pub fn usage() -> String {
    use mandara_i18n::{t, tf};
    let b = mandara_version::companions::BOOT_LOOK.binary;
    let rows = [
        (format!("{b} --companion-info"), t("print the companion's id, version and protocol as JSON")),
        (format!("{b} --version"), t("print the version")),
        (format!("{b} serve"), t("serve one request on standard input")),
        (format!("{b} admin apply <request.json> [--op ID]"), t("the root side (through pkexec)")),
        (format!("{b} admin restore <latest|ID> [--op ID]"), t("the root side (through pkexec)")),
    ];
    let width = rows.iter().map(|(command, _)| command.chars().count()).max().unwrap_or(0);
    let mut out = tf("{binary}: Mandara's Boot look engine, started by the shell.", &[("binary", &b)]);
    out.push_str("\n\n");
    out.push_str(t("Usage:"));
    for (command, what) in rows {
        out.push_str(&format!("\n  {command:<width$}  {what}"));
    }
    out.push_str("\n\n");
    out.push_str(&tf("Install or update it in Mandara Studio → Themes → Boot, or with {command}.", &[("command", &"`mandara companion install boot-look`")]));
    out
}

#[cfg(test)]
mod usage_tests {
    /// The help comes in your language, with every command and flag as it
    /// is typed.
    #[test]
    fn the_help_is_translated_and_keeps_its_commands() {
        let english = mandara_i18n::with_language(Some(mandara_i18n::Lang::En), super::usage);
        let french = mandara_i18n::with_language(Some(mandara_i18n::Lang::Fr), super::usage);
        assert_ne!(english, french);
        assert!(english.contains("Usage:") && !french.contains("Usage:"));
        for typed in ["mandara-boot-look --companion-info", "mandara-boot-look --version", "mandara-boot-look serve", "admin apply <request.json> [--op ID]", "admin restore <latest|ID> [--op ID]", "`mandara companion install boot-look`"] {
            assert!(english.contains(typed) && french.contains(typed), "{typed}");
        }
    }
}
