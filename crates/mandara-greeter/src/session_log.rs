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

use std::io::{self, Write as _};
use std::os::fd::{IntoRawFd as _, RawFd};
use std::os::unix::net::UnixStream;
use std::path::Path;

/// systemd's stdout stream socket.
pub const JOURNAL_STDOUT: &str = "/run/systemd/journal/stdout";
/// The journal identifier of a desktop session's output.
pub const SESSION_IDENTIFIER: &str = "mandara-session";
/// The journal identifier of the login screen compositor's output.
pub const GREETER_IDENTIFIER: &str = "mandara-greeter";
/// syslog priorities: stdout lines are informational, stderr lines errors.
const STDOUT_PRIORITY: u8 = 6;
const STDERR_PRIORITY: u8 = 3;

/// The header that opens a journal stdout stream (systemd's
/// `sd_journal_stream_fd` protocol): the identifier, an empty unit id, the
/// priority, `level_prefix` 0 (a line starting with `<n>` stays text), and
/// no forwarding to syslog, the kernel log or the console.
pub fn header(identifier: &str, priority: u8) -> Vec<u8> {
    format!("{identifier}\n\n{priority}\n0\n0\n0\n0\n").into_bytes()
}

/// Opens a journal stream at `socket` for `identifier` at `priority`.
fn stream(socket: &Path, identifier: &str, priority: u8) -> io::Result<UnixStream> {
    let mut stream = UnixStream::connect(socket)?;
    stream.write_all(&header(identifier, priority))?;
    // Only written to: the journal never answers.
    stream.shutdown(std::net::Shutdown::Read)?;
    Ok(stream)
}

/// Points fds 1 and 2 at journal streams from `socket` labelled
/// `identifier`, each falling back to `/dev/null`. Returns how many went to
/// the journal.
pub fn redirect_at(socket: &Path, identifier: &str) -> usize {
    let mut journaled = 0;
    for (fd, priority) in [(1, STDOUT_PRIORITY), (2, STDERR_PRIORITY)] {
        let target = match stream(socket, identifier, priority) {
            Ok(stream) => {
                journaled += 1;
                stream.into_raw_fd()
            }
            Err(_) => match std::fs::OpenOptions::new().write(true).open("/dev/null") {
                Ok(null) => null.into_raw_fd(),
                Err(_) => continue,
            },
        };
        dup_onto(target, fd);
    }
    journaled
}

/// Points stdout and stderr at the journal (see [`redirect_at`]).
pub fn redirect(identifier: &str) -> usize {
    redirect_at(Path::new(JOURNAL_STDOUT), identifier)
}

/// Moves `from` onto `to`, closing `from`.
fn dup_onto(from: RawFd, to: RawFd) {
    // SAFETY: `from` is an fd this process just opened and owns; dup2
    // replaces `to` atomically, then the original is closed.
    unsafe {
        let _ = libc::dup2(from, to);
        if from != to {
            let _ = libc::close(from);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::Read as _;
    use std::os::unix::net::UnixListener;

    #[test]
    fn the_header_follows_the_stdout_stream_protocol() {
        assert_eq!(header(SESSION_IDENTIFIER, STDOUT_PRIORITY), b"mandara-session\n\n6\n0\n0\n0\n0\n");
        assert_eq!(header(GREETER_IDENTIFIER, STDERR_PRIORITY), b"mandara-greeter\n\n3\n0\n0\n0\n0\n");
    }

    #[test]
    fn a_stream_sends_the_header_then_the_output() {
        let dir = tempfile::tempdir().unwrap();
        let socket = dir.path().join("stdout");
        let listener = UnixListener::bind(&socket).unwrap();
        let mut client = stream(&socket, SESSION_IDENTIFIER, STDERR_PRIORITY).unwrap();
        client.write_all(b"cage: hello\n").unwrap();
        drop(client);
        let (mut peer, _) = listener.accept().unwrap();
        let mut got = Vec::new();
        peer.read_to_end(&mut got).unwrap();
        assert_eq!(got, b"mandara-session\n\n3\n0\n0\n0\n0\ncage: hello\n");
    }

    #[test]
    fn no_journal_is_an_error_not_a_hang() {
        let dir = tempfile::tempdir().unwrap();
        assert!(stream(&dir.path().join("missing"), SESSION_IDENTIFIER, STDOUT_PRIORITY).is_err());
    }
}
