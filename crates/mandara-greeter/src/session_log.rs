//! Session output goes to the journal, never to the console.
//!
//! greetd connects a session's stdout and stderr to the login VT, so the
//! login compositor's and the desktop's own logs would print onto it and
//! show whenever the VT is in text mode. The handoff moves both onto
//! systemd's stdout stream socket instead (what `systemd-cat` does), so the
//! logs stay readable with `journalctl -t mandara-session` (or
//! `mandara-greeter` for the login screen's own compositor) and never reach
//! the console. Without a journal (FreeBSD, other init systems, any error)
//! they go to `/dev/null`.
//!
//! Like a systemd service's output, both fds share one stream at
//! informational priority with `level_prefix` on: compositors write routine
//! lines to stderr, so stderr is not an error by itself, and a line opened
//! with `<n>` (`sd-daemon.h`) keeps its own level. `JOURNAL_STREAM` names
//! the stream, so programs that log to the journal natively (the shell
//! does) know their stderr is already the journal and don't store each
//! message twice.

use std::io::{self, Write as _};
use std::os::fd::IntoRawFd as _;
use std::os::unix::net::UnixStream;
use std::path::Path;

/// systemd's stdout stream socket.
pub const JOURNAL_STDOUT: &str = "/run/systemd/journal/stdout";
/// The variable naming the journal stream stdout and stderr go to
/// (`<device>:<inode>`, systemd's convention).
pub const JOURNAL_STREAM: &str = "JOURNAL_STREAM";
/// The journal identifier of a desktop session's output.
pub const SESSION_IDENTIFIER: &str = "mandara-session";
/// The journal identifier of the login screen compositor's output.
pub const GREETER_IDENTIFIER: &str = "mandara-greeter";
/// syslog priority of a line without a `<n>` prefix: informational, as
/// systemd gives a service's stdout and stderr.
const PRIORITY: u8 = 6;

/// The header that opens a journal stdout stream (systemd's
/// `sd_journal_stream_fd` protocol): the identifier, an empty unit id, the
/// default priority, `level_prefix` 1 (a line opened with `<n>` is logged
/// at level n), and no forwarding to syslog, the kernel log or the console.
pub fn header(identifier: &str, priority: u8) -> Vec<u8> {
    format!("{identifier}\n\n{priority}\n1\n0\n0\n0\n").into_bytes()
}

/// Opens a journal stream at `socket` for `identifier` at `priority`.
fn stream(socket: &Path, identifier: &str, priority: u8) -> io::Result<UnixStream> {
    let mut stream = UnixStream::connect(socket)?;
    stream.write_all(&header(identifier, priority))?;
    // Only written to: the journal never answers.
    stream.shutdown(std::net::Shutdown::Read)?;
    Ok(stream)
}

/// `JOURNAL_STREAM`'s value for `stream`: its `<device>:<inode>`, as
/// systemd sets it for a service (`sd_journal_stream_fd(3)`).
fn stream_id(stream: &UnixStream) -> Option<String> {
    use std::os::unix::fs::MetadataExt as _;
    let meta = std::fs::File::from(std::os::fd::OwnedFd::from(stream.try_clone().ok()?)).metadata().ok()?;
    Some(format!("{}:{}", meta.dev(), meta.ino()))
}

/// Points fds 1 and 2 at one journal stream from `socket` labelled
/// `identifier`, or at `/dev/null` without one. Returns the stream's
/// `JOURNAL_STREAM` value when the output went to the journal.
pub fn redirect_at(socket: &Path, identifier: &str) -> Option<String> {
    let (target, id) = match stream(socket, identifier, PRIORITY) {
        Ok(stream) => {
            let id = stream_id(&stream);
            (stream.into_raw_fd(), id)
        }
        Err(_) => (std::fs::OpenOptions::new().write(true).open("/dev/null").ok()?.into_raw_fd(), None),
    };
    // SAFETY: `target` is an fd this process just opened and owns; dup2
    // replaces 1 and 2 atomically, then the original is closed.
    unsafe {
        let _ = libc::dup2(target, 1);
        let _ = libc::dup2(target, 2);
        if target > 2 {
            let _ = libc::close(target);
        }
    }
    id
}

/// Points stdout and stderr at the journal (see [`redirect_at`]).
pub fn redirect(identifier: &str) -> Option<String> {
    redirect_at(Path::new(JOURNAL_STDOUT), identifier)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::Read as _;
    use std::os::unix::net::UnixListener;

    /// Informational by default, `<n>` prefixes honoured, nothing
    /// forwarded: stderr's routine lines never land at err.
    #[test]
    fn the_header_follows_the_stdout_stream_protocol() {
        assert_eq!(PRIORITY, 6);
        assert_eq!(header(SESSION_IDENTIFIER, PRIORITY), b"mandara-session\n\n6\n1\n0\n0\n0\n");
        assert_eq!(header(GREETER_IDENTIFIER, PRIORITY), b"mandara-greeter\n\n6\n1\n0\n0\n0\n");
    }

    #[test]
    fn the_stream_is_named_for_journal_stream() {
        use std::os::unix::fs::MetadataExt as _;
        let dir = tempfile::tempdir().unwrap();
        let socket = dir.path().join("stdout");
        let _listener = UnixListener::bind(&socket).unwrap();
        let client = stream(&socket, SESSION_IDENTIFIER, PRIORITY).unwrap();
        let meta = std::fs::File::from(std::os::fd::OwnedFd::from(client.try_clone().unwrap())).metadata().unwrap();
        assert_eq!(stream_id(&client), Some(format!("{}:{}", meta.dev(), meta.ino())));
    }

    #[test]
    fn a_stream_sends_the_header_then_the_output() {
        let dir = tempfile::tempdir().unwrap();
        let socket = dir.path().join("stdout");
        let listener = UnixListener::bind(&socket).unwrap();
        let mut client = stream(&socket, SESSION_IDENTIFIER, PRIORITY).unwrap();
        client.write_all(b"cage: hello\n<3>cage: no outputs\n").unwrap();
        drop(client);
        let (mut peer, _) = listener.accept().unwrap();
        let mut got = Vec::new();
        peer.read_to_end(&mut got).unwrap();
        assert_eq!(got, b"mandara-session\n\n6\n1\n0\n0\n0\ncage: hello\n<3>cage: no outputs\n");
    }

    #[test]
    fn no_journal_is_an_error_not_a_hang() {
        let dir = tempfile::tempdir().unwrap();
        assert!(stream(&dir.path().join("missing"), SESSION_IDENTIFIER, PRIORITY).is_err());
    }
}
