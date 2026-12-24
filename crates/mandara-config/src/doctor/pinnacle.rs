//! Pinnacle's config is the person's own Rust or Lua program, which nothing
//! can check without running it. The doctor reads the one settings file
//! there is, `pinnacle.toml`, enough to say whether Pinnacle can start that
//! program, and never runs it.

use std::ffi::OsString;
use std::path::Path;

use super::{CompositorCheck, DiagKind, Diagnostic, Output, ParseContext, Severity};
use crate::compositor::Target;

pub struct Pinnacle;

/// The note shown with every check.
pub const NOTE: &str = mandara_i18n::tk(
    "Pinnacle's settings are your own program in ~/.config/pinnacle. Mandara reads which program pinnacle.toml starts, never runs it, and writes nothing there.",
);

impl CompositorCheck for Pinnacle {
    fn target(&self) -> Target {
        Target::Pinnacle
    }
    fn program(&self) -> &'static str {
        "pinnacle"
    }
    fn args(&self, _: &Path) -> Vec<OsString> {
        vec!["--version".into()]
    }
    // Without a file Pinnacle runs its built-in config.
    fn needs_config(&self) -> bool {
        false
    }
    // Only the version needs the program.
    fn reads_without_program(&self, config: &Path) -> bool {
        config.is_file() || std::env::var_os("PINNACLE_GRPC_SOCKET").is_some()
    }
    fn parse(&self, out: &Output, ctx: &ParseContext) -> Vec<Diagnostic> {
        if !out.success {
            return Vec::new();
        }
        let mut found = Vec::new();
        if let Some(text) = super::read_small(&ctx.root) {
            found.extend(startup_problem(&text, &ctx.root));
        }
        let mut note = Diagnostic::new(Severity::Info, mandara_i18n::t(NOTE));
        note.read_only = true;
        found.push(note);
        found
    }
    fn line_key(&self, line: &str) -> Option<String> {
        let key = line.split_once('=')?.0.trim();
        (!key.is_empty() && !key.starts_with('#')).then(|| key.to_owned())
    }
}

/// Why Pinnacle would fall back to its built-in config: the file isn't
/// TOML, or `run` isn't a program with its arguments.
fn startup_problem(text: &str, root: &Path) -> Option<Diagnostic> {
    let line_of = |at: usize| text[..text.floor_char_boundary(at)].matches('\n').count() + 1;
    let mut problem = match toml_edit::Document::parse(text) {
        Err(err) => Diagnostic::new(Severity::Error, err.message().to_owned())
            .at(root, line_of(err.span().map_or(0, |span| span.start)), None)
            .kind(DiagKind::SyntaxError),
        Ok(document) => {
            let run = document.get("run")?;
            let starts = run
                .as_array()
                .is_some_and(|words| !words.is_empty() && words.iter().all(|word| word.is_str()));
            if starts {
                return None;
            }
            Diagnostic::new(
                Severity::Error,
                mandara_i18n::t("`run` must list your config program and its arguments, like [\"cargo\", \"run\"]."),
            )
            .at(root, line_of(run.span().map_or(0, |span| span.start)), None)
            .kind(DiagKind::InvalidValue)
            .key("run")
        }
    };
    problem.read_only = true;
    Some(problem)
}

#[cfg(test)]
mod tests {
    use super::*;

    const ROOT: &str = "/untouched/pinnacle.toml";

    #[test]
    fn the_check_only_asks_for_the_version() {
        assert_eq!(Pinnacle.args(Path::new(ROOT)), [OsString::from("--version")]);
        assert!(!Pinnacle.needs_config());
        let ctx = ParseContext::new(Target::Pinnacle, Path::new(ROOT));
        let out = |success| Output { stdout: "pinnacle 0.2.2\n\nBuild Info:".into(), stderr: String::new(), success };
        let found = Pinnacle.parse(&out(true), &ctx);
        assert_eq!(found.len(), 1);
        assert!(found[0].read_only && found[0].severity == Severity::Info);
        assert!(Pinnacle.parse(&out(false), &ctx).is_empty());
        assert_eq!(crate::compositor::parse_version("pinnacle 0.2.2\n\nBuild Info:"), Some((0, 2)));
    }

    /// Pinnacle is often run from the folder it was built in.
    #[test]
    fn a_config_is_read_without_pinnacle_on_the_path() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path().join("pinnacle.toml");
        std::fs::write(&root, "run = []\n").unwrap();
        let env = super::super::CheckEnv { argv: Some(vec!["/nonexistent/pinnacle".into()]), ..Default::default() };
        let report = super::super::check_with(Target::Pinnacle, &root, &env);
        assert_eq!(report.status, super::super::CheckerStatus::Ran);
        assert_eq!(report.diagnostics.iter().filter(|d| d.severity == Severity::Error).count(), 1);
        assert!(report.diagnostics.iter().any(|d| d.severity == Severity::Info));
    }

    #[test]
    fn only_a_file_pinnacle_cannot_use_is_a_problem() {
        for fine in ["", "run = [\"cargo\", \"run\"]\n", "no_xwayland = true\n[envs]\nA = \"b\"\n"] {
            assert!(startup_problem(fine, Path::new(ROOT)).is_none(), "{fine}");
        }
        let broken = startup_problem("run = [\"lua\"]\n[envs\n", Path::new(ROOT)).unwrap();
        assert_eq!((broken.kind, broken.line), (DiagKind::SyntaxError, Some(2)));
        for wrong in ["run = \"cargo run\"", "run = []", "run = [1]"] {
            let found = startup_problem(&format!("# mine\n{wrong}\n"), Path::new(ROOT)).unwrap();
            assert_eq!((found.kind, found.line, found.key.as_deref()), (DiagKind::InvalidValue, Some(2), Some("run")));
        }
    }
}
