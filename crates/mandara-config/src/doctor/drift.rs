//! DriftWM keeps its settings in `~/.config/driftwm/config.toml`.
//! `driftwm --check-config` validates that file and exits without starting
//! the compositor. Mandara changes only its colours there, once DriftWM is
//! turned on in App themes.

use std::ffi::OsString;
use std::path::Path;

use super::{CompositorCheck, Diagnostic, Output, ParseContext, Severity};
use crate::compositor::Target;

pub struct Drift;

/// The availability note shown instead of "All good".
pub const NOTE: &str = mandara_i18n::tk(
    "DriftWM settings stay in ~/.config/driftwm/config.toml. Mandara follows its bookmarks. It changes nothing there but DriftWM's colours, and only after you turn on DriftWM in App themes.",
);

impl CompositorCheck for Drift {
    fn target(&self) -> Target {
        Target::Drift
    }
    fn program(&self) -> &'static str {
        "driftwm"
    }
    fn args(&self, _: &Path) -> Vec<OsString> {
        vec!["--check-config".into()]
    }
    fn needs_config(&self) -> bool {
        false
    }
    fn parse(&self, out: &Output, _: &ParseContext) -> Vec<Diagnostic> {
        if out.success {
            let mut info = Diagnostic::new(Severity::Info, mandara_i18n::t(NOTE));
            info.read_only = true;
            return vec![info];
        }
        let text = if out.stderr.trim().is_empty() {
            out.stdout.trim()
        } else {
            out.stderr.trim()
        };
        if text.is_empty() {
            return Vec::new();
        }
        let mut error = Diagnostic::new(Severity::Error, text.to_string());
        error.read_only = true;
        vec![error]
    }
    fn line_key(&self, _: &str) -> Option<String> {
        None
    }
    fn verified(&self) -> bool {
        false
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn driftwm_check_validates_without_a_config_path() {
        assert_eq!(
            Drift.args(Path::new("/untouched/config.toml")),
            [OsString::from("--check-config")]
        );
        assert!(!Drift.needs_config());
        let ctx = ParseContext::new(Target::Drift, Path::new("/untouched/config.toml"));
        let ok = Drift.parse(
            &Output {
                stdout: String::new(),
                stderr: String::new(),
                success: true,
            },
            &ctx,
        );
        assert_eq!(ok.len(), 1);
        assert!(ok[0].read_only && ok[0].severity == Severity::Info);
        let bad = Drift.parse(
            &Output {
                stdout: String::new(),
                stderr: "unknown key".into(),
                success: false,
            },
            &ctx,
        );
        assert_eq!(bad.len(), 1);
        assert_eq!(bad[0].severity, Severity::Error);
        assert!(Target::Drift.self_configured());
        assert_eq!(Target::parse("driftwm"), Some(Target::Drift));
    }
}
