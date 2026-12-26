//! dwl has no config file: its settings are a C header compiled into it, so
//! there is nothing for the doctor to read. It asks dwl for its version and
//! says where the settings are.

use std::ffi::OsString;
use std::path::Path;

use super::{CompositorCheck, Diagnostic, Output, ParseContext, Severity};
use crate::compositor::Target;

pub struct Dwl;

/// The note shown with every check.
pub const NOTE: &str = mandara_i18n::tk(
    "dwl has no config file. Its settings and shortcuts are in the config.h it is built from, so there is nothing for Mandara to check or change.",
);

impl CompositorCheck for Dwl {
    fn target(&self) -> Target {
        Target::Dwl
    }
    fn program(&self) -> &'static str {
        "dwl"
    }
    fn args(&self, _: &Path) -> Vec<OsString> {
        vec![self.version_flag().into()]
    }
    fn version_flag(&self) -> &'static str {
        "-v"
    }
    fn needs_config(&self) -> bool {
        false
    }
    // What there is to say doesn't depend on the program, which many people
    // run from the folder they built it in.
    fn reads_without_program(&self, _: &Path) -> bool {
        true
    }
    // `dwl -v` prints its version to standard error and exits with 1.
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
    fn the_check_only_asks_for_the_version() {
        assert_eq!(Dwl.args(Path::new("/nowhere")), [OsString::from("-v")]);
        assert!(!Dwl.needs_config());
        assert!(Dwl.reads_without_program(Path::new("/nowhere")), "a dwl that isn't on PATH gets the note too");
        let out = Output { stdout: String::new(), stderr: "dwl v0.9\n".into(), success: false };
        assert!(!Dwl.rejected(&out), "dwl exits with 1 after printing its version");
        let found = Dwl.parse(&out, &ParseContext::new(Target::Dwl, Path::new("/nowhere")));
        assert_eq!(found.len(), 1);
        assert!(found[0].read_only && found[0].severity == Severity::Info);
        assert_eq!(crate::compositor::parse_version(&out.stderr), Some((0, 9)));
    }
}
