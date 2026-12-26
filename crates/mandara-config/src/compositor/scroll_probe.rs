//! Which of scroll's newer window looks the installed version takes.
//!
//! Its releases and its development tree both call themselves `1.13-dev`,
//! so the version can't tell: scroll's own checker is asked once.

use std::ffi::OsString;
use std::sync::OnceLock;

static BLUR: OnceLock<bool> = OnceLock::new();

/// Whether the installed scroll can blur behind windows, with the doctor's
/// private runtime dir and time limit; `false` when it can't be asked. Its
/// answer is kept for this process; without one the next call asks again.
/// Runs a program: keep it off the UI thread.
pub fn has_blur() -> bool {
    remember(&BLUR, || accepts("default_decoration blur true\n")).unwrap_or_default()
}

/// What [`has_blur`] has learned so far; `None` before it was answered.
pub fn blur_known() -> Option<bool> {
    BLUR.get().copied()
}

fn remember(known: &OnceLock<bool>, ask: impl FnOnce() -> Option<bool>) -> Option<bool> {
    known.get().copied().or_else(|| ask().map(|answer| *known.get_or_init(|| answer)))
}

/// Whether `scroll --validate` accepts `config`; `None` when it couldn't be
/// started or didn't finish.
fn accepts(config: &str) -> Option<bool> {
    let dir = crate::doctor::PrivateDir::new().ok()?;
    let file = dir.path().join("config");
    std::fs::write(&file, config).ok()?;
    let argv: [OsString; 4] = ["scroll".into(), "--validate".into(), "--config".into(), file.into()];
    crate::doctor::run_isolated(&argv, crate::doctor::SWAY_CHECK_ENV)
        .map(|out| out.success && !crate::doctor::sway_has_error(&format!("{}{}", out.stdout, out.stderr)))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_an_answer_is_kept() {
        let known = OnceLock::new();
        assert_eq!(remember(&known, || None), None, "it timed out");
        assert_eq!(remember(&known, || Some(true)), Some(true), "asked again");
        assert_eq!(remember(&known, || unreachable!()), Some(true));
    }
}
