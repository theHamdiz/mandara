//! Stderr follows RUST_LOG; crash diagnostics reach the journal independently.

use tracing::Subscriber;
use tracing_subscriber::{
    EnvFilter, Layer as _, filter::FilterExt as _, filter::LevelFilter, fmt::MakeWriter, layer::SubscriberExt as _,
};

/// Where routine (below WARN) log lines go.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Route {
    /// Filtered lines go to stderr; the journal only gets WARN and above.
    Stderr,
    /// Filtered lines go to the journal only; stderr stays silent.
    Journal,
}

/// A Linux virtual console (`/dev/ttyN`, `/dev/console`) is a screen the user
/// sees between the greeter and the desktop; a pty or pipe is not.
pub fn is_vt_name(name: &std::path::Path) -> bool {
    let Some(name) = name.to_str() else { return false };
    name == "/dev/console"
        || name
            .strip_prefix("/dev/tty")
            .is_some_and(|n| !n.is_empty() && n.bytes().all(|b| b.is_ascii_digit()))
}

/// Picks the log route: with the journal reachable, lines go there alone
/// when stderr is a VT (the user would see them) or already the journal (a
/// systemd service, or a Mandara Login session: they would be stored twice).
pub fn route(stderr_is_vt: bool, stderr_is_journal: bool, journal_available: bool) -> Route {
    if (stderr_is_vt || stderr_is_journal) && journal_available { Route::Journal } else { Route::Stderr }
}

/// Whether `journal_stream` (`JOURNAL_STREAM`, `<device>:<inode>`) names the
/// file with `dev` and `ino`.
pub fn names_stream(journal_stream: &str, dev: u64, ino: u64) -> bool {
    journal_stream.split_once(':').is_some_and(|(d, i)| d.parse() == Ok(dev) && i.parse() == Ok(ino))
}

/// Whether stderr (fd 2) is the journal stream `JOURNAL_STREAM` names
/// (systemd sets it for services; Mandara Login's handoff for sessions).
pub fn stderr_is_journal() -> bool {
    use std::os::unix::fs::MetadataExt as _;
    let Some(stream) = std::env::var_os("JOURNAL_STREAM") else { return false };
    std::fs::metadata("/proc/self/fd/2").is_ok_and(|m| stream.to_str().is_some_and(|s| names_stream(s, m.dev(), m.ino())))
}

/// Whether log lines on stderr get colours: only on a terminal, and never
/// when `NO_COLOR` is set to anything but an empty value (no-color.org).
pub fn stderr_colours() -> bool {
    // SAFETY: isatty only inspects fd 2.
    colours(unsafe { libc::isatty(2) == 1 }, std::env::var_os("NO_COLOR").as_deref())
}

/// [`stderr_colours`] from whether stderr is a terminal and `NO_COLOR`.
pub fn colours(terminal: bool, no_color: Option<&std::ffi::OsStr>) -> bool {
    terminal && no_color.is_none_or(|v| v.is_empty())
}

/// Whether stderr (fd 2) is a Linux VT.
pub fn stderr_is_vt() -> bool {
    // SAFETY: isatty only inspects fd 2.
    if unsafe { libc::isatty(2) } != 1 {
        return false;
    }
    std::fs::read_link("/proc/self/fd/2").is_ok_and(|p| is_vt_name(&p))
}

pub fn subscriber<W>(
    stderr: W,
    journal: Option<crate::journal::Journal>,
    filter: EnvFilter,
    route: Route,
    ansi: bool,
) -> impl Subscriber + Send + Sync
where
    W: for<'a> MakeWriter<'a> + Send + Sync + 'static,
{
    let to_journal = route == Route::Journal && journal.is_some();
    let (stderr_filter, journal_filter) = if to_journal {
        (EnvFilter::new("off"), filter)
    } else {
        (filter, EnvFilter::new("off"))
    };
    tracing_subscriber::registry()
        .with(
            tracing_subscriber::fmt::layer()
                .with_ansi(ansi)
                .with_writer(stderr)
                .with_filter(stderr_filter),
        )
        // WARN and above always reach the journal, whatever the filter says.
        .with(journal.map(|journal| journal.with_filter(journal_filter.or(LevelFilter::WARN))))
}

#[cfg(test)]
mod tests {
    #[test]
    fn stderr_keeps_its_filter_when_the_journal_is_unavailable() {
        let stderr = tempfile::NamedTempFile::new().unwrap();
        let subscriber = super::subscriber(stderr.reopen().unwrap(), None, "info".into(), super::Route::Stderr, false);
        tracing::subscriber::with_default(subscriber, || {
            tracing::debug!("hidden detail");
            tracing::info!("routine message");
            tracing::warn!("warning");
        });
        let text = std::fs::read_to_string(stderr.path()).unwrap();
        assert!(!text.contains("hidden detail"));
        assert!(text.contains("routine message"));
        assert!(text.contains("warning"));
    }

    #[test]
    fn vt_names_are_told_from_ptys_and_files() {
        use std::path::Path;
        assert!(super::is_vt_name(Path::new("/dev/tty1")));
        assert!(super::is_vt_name(Path::new("/dev/tty12")));
        assert!(super::is_vt_name(Path::new("/dev/console")));
        assert!(!super::is_vt_name(Path::new("/dev/pts/0")));
        assert!(!super::is_vt_name(Path::new("/dev/tty")));
        assert!(!super::is_vt_name(Path::new("/dev/ttyS0")));
        assert!(!super::is_vt_name(Path::new("pipe:[123]")));
    }

    #[test]
    fn a_vt_or_a_journal_stderr_with_a_journal_routes_to_the_journal() {
        use super::{Route, route};
        assert_eq!(route(true, false, true), Route::Journal);
        assert_eq!(route(true, false, false), Route::Stderr);
        // stderr already is the journal (a Mandara Login session or a
        // service): only the journal layer writes, so nothing is stored twice.
        assert_eq!(route(false, true, true), Route::Journal);
        assert_eq!(route(false, true, false), Route::Stderr);
        assert_eq!(route(false, false, true), Route::Stderr);
        assert_eq!(route(false, false, false), Route::Stderr);
    }

    #[test]
    fn journal_stream_names_one_file() {
        assert!(super::names_stream("64768:1234", 64768, 1234));
        assert!(!super::names_stream("64768:1235", 64768, 1234));
        assert!(!super::names_stream("1:1234", 64768, 1234));
        assert!(!super::names_stream("", 64768, 1234));
        assert!(!super::names_stream("64768", 64768, 1234));
    }

    /// Lines written to a journal stream (or any non-terminal) carry no
    /// colour codes, and neither does a terminal with `NO_COLOR` set.
    #[test]
    fn non_terminal_stderr_gets_no_colour_codes() {
        use super::colours;
        use std::ffi::OsStr;
        assert!(colours(true, None));
        assert!(colours(true, Some(OsStr::new(""))), "an empty NO_COLOR is unset");
        assert!(!colours(true, Some(OsStr::new("1"))));
        assert!(!colours(false, None));
        for ansi in [colours(false, None), colours(true, Some(OsStr::new("1")))] {
            let stderr = tempfile::NamedTempFile::new().unwrap();
            let subscriber = super::subscriber(stderr.reopen().unwrap(), None, "info".into(), super::Route::Stderr, ansi);
            tracing::subscriber::with_default(subscriber, || tracing::warn!("plain"));
            let text = std::fs::read_to_string(stderr.path()).unwrap();
            assert!(text.contains("plain") && !text.contains('\x1b'), "{text:?}");
        }
    }
}
