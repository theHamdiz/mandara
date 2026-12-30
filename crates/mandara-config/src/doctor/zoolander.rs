//! Zoolander's config is the person's own Lua program. Zoolander checks it as
//! it loads it and keeps the last one that worked, so there is nothing for
//! the doctor to run: it never evaluates the program, and says where the
//! settings are.

use std::ffi::OsString;
use std::path::Path;

use super::{CompositorCheck, Diagnostic, Output, ParseContext, Severity};
use crate::compositor::Target;

pub struct Zoolander;

/// The note shown with every check.
pub const NOTE: &str = mandara_i18n::tk(
    "Zoolander's settings are your own Lua program in ~/.config/zoolander. Zoolander checks it when it loads it. Mandara never runs it and writes nothing there.",
);

impl CompositorCheck for Zoolander {
    fn target(&self) -> Target {
        Target::Zoolander
    }
    fn program(&self) -> &'static str {
        "zoolander"
    }
    // It has no option for its version. This one prints a list and exits
    // without reading the config.
    fn args(&self, _: &Path) -> Vec<OsString> {
        vec!["--help".into()]
    }
    fn version_flag(&self) -> &'static str {
        "--help"
    }
    fn needs_config(&self) -> bool {
        false
    }
    fn reads_without_program(&self, _: &Path) -> bool {
        true
    }
    fn rejected(&self, _: &Output) -> bool {
        false
    }
    fn parse(&self, _: &Output, _: &ParseContext) -> Vec<Diagnostic> {
        let mut note = Diagnostic::new(Severity::Info, mandara_i18n::t(NOTE));
        note.read_only = true;
        vec![note]
    }
    fn line_key(&self, _: &str) -> Option<String> {
        None
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_check_never_runs_the_config() {
        assert_eq!(Zoolander.args(Path::new("/nowhere/init.lua")), [OsString::from("--help")]);
        assert!(!Zoolander.needs_config() && Zoolander.reads_without_program(Path::new("/nowhere")));
        let out = Output { stdout: "usage".into(), stderr: String::new(), success: true };
        let found = Zoolander.parse(&out, &ParseContext::new(Target::Zoolander, Path::new("/nowhere/init.lua")));
        assert_eq!(found.len(), 1);
        assert!(found[0].read_only && found[0].severity == Severity::Info);
    }
}
