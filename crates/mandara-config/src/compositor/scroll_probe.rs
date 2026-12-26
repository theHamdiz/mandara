//! Which of scroll's newer window looks the installed version takes.
//!
//! Its releases and its development tree both call themselves `1.13-dev`,
//! so the version can't tell: scroll's own checker is asked once.

use std::ffi::OsString;
use std::sync::OnceLock;

static BLUR: OnceLock<bool> = OnceLock::new();

/// Whether the installed scroll can blur behind windows. Asked once per
/// process, with the doctor's private runtime dir and time limit; `false`
/// without scroll. Runs a program the first time: keep it off the UI
/// thread.
pub fn has_blur() -> bool {
    *BLUR.get_or_init(|| accepts("default_decoration blur true\n"))
}

/// [`has_blur`] for the UI thread: `None` until the answer is known, which
/// the first call asks for in the background.
pub fn blur_known() -> Option<bool> {
    static ASKED: std::sync::Once = std::sync::Once::new();
    if let Some(known) = BLUR.get() {
        return Some(*known);
    }
    ASKED.call_once(|| {
        let _ = std::thread::Builder::new().name("scroll-probe".into()).spawn(has_blur);
    });
    None
}

/// Whether `scroll --validate` accepts `config`.
fn accepts(config: &str) -> bool {
    let Ok(dir) = crate::doctor::PrivateDir::new() else { return false };
    let file = dir.path().join("config");
    if std::fs::write(&file, config).is_err() {
        return false;
    }
    let argv: [OsString; 4] = ["scroll".into(), "--validate".into(), "--config".into(), file.into()];
    crate::doctor::run_isolated(&argv, crate::doctor::SWAY_CHECK_ENV)
        .is_some_and(|out| out.success && !crate::doctor::sway_has_error(&format!("{}{}", out.stdout, out.stderr)))
}
