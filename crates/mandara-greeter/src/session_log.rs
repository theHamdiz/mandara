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
//!
//! Opening the stream never holds up a login: the connect and the header
//! are non-blocking and given [`OPEN_LIMIT`] in all, after which the
//! output goes to `/dev/null`. Once open, the stream blocks like a systemd
//! service's own stdout: a non-blocking stdout or stderr would hand
//! programs `EAGAIN` whenever journald falls behind, which drops lines at
//! best and, for programs that treat a failed print as fatal, ends the
//! session.

use std::io::{self, Write as _};
use std::os::fd::{AsRawFd as _, FromRawFd as _, IntoRawFd as _, OwnedFd};
use std::os::unix::net::UnixStream;
use std::path::Path;
use std::time::{Duration, Instant};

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
/// The longest opening the journal stream may take (connect and header).
pub const OPEN_LIMIT: Duration = Duration::from_millis(250);
/// How soon a connect refused for a full backlog is tried again.
const RETRY: Duration = Duration::from_millis(10);

/// The header that opens a journal stdout stream (systemd's
/// `sd_journal_stream_fd` protocol): the identifier, an empty unit id, the
/// default priority, `level_prefix` 1 (a line opened with `<n>` is logged
/// at level n), and no forwarding to syslog, the kernel log or the console.
pub fn header(identifier: &str, priority: u8) -> Vec<u8> {
    format!("{identifier}\n\n{priority}\n1\n0\n0\n0\n").into_bytes()
}

/// Opens a journal stream at `socket` for `identifier` at `priority`.
fn stream(socket: &Path, identifier: &str, priority: u8) -> io::Result<UnixStream> {
    stream_within(socket, identifier, priority, OPEN_LIMIT)
}

/// [`stream`] that gives up after `limit`: a journal that doesn't take the
/// connection or the header in time is treated as no journal.
fn stream_within(socket: &Path, identifier: &str, priority: u8, limit: Duration) -> io::Result<UnixStream> {
    let deadline = Instant::now() + limit;
    let stream = connect_by(socket, deadline)?;
    let header = header(identifier, priority);
    let mut sent = 0;
    while sent < header.len() {
        match (&stream).write(&header[sent..]) {
            Ok(0) => return Err(io::ErrorKind::WriteZero.into()),
            Ok(n) => sent += n,
            Err(e) if e.kind() == io::ErrorKind::Interrupted => {}
            Err(e) if e.kind() == io::ErrorKind::WouldBlock => wait_writable(&stream, deadline)?,
            Err(e) => return Err(e),
        }
    }
    // From here on it blocks like any service's stdout (see the module).
    stream.set_nonblocking(false)?;
    // Only written to: the journal never answers.
    stream.shutdown(std::net::Shutdown::Read)?;
    Ok(stream)
}

/// A non-blocking connect to `socket`, retried while the listener's backlog
/// is full, until `deadline`.
fn connect_by(socket: &Path, deadline: Instant) -> io::Result<UnixStream> {
    use std::os::unix::ffi::OsStrExt as _;
    // SAFETY: a plain socket(2) call; the fd is owned right away.
    let fd = unsafe { libc::socket(libc::AF_UNIX, libc::SOCK_STREAM | libc::SOCK_NONBLOCK | libc::SOCK_CLOEXEC, 0) };
    if fd < 0 {
        return Err(io::Error::last_os_error());
    }
    // SAFETY: `fd` was just returned by socket(2) and nothing else owns it.
    let stream = UnixStream::from(unsafe { OwnedFd::from_raw_fd(fd) });
    // SAFETY: sockaddr_un is plain data; all zeroes is a valid value.
    let mut addr: libc::sockaddr_un = unsafe { std::mem::zeroed() };
    addr.sun_family = libc::AF_UNIX as libc::sa_family_t;
    let path = socket.as_os_str().as_bytes();
    if path.len() >= addr.sun_path.len() {
        return Err(io::Error::new(io::ErrorKind::InvalidInput, "journal socket path too long"));
    }
    for (to, from) in addr.sun_path.iter_mut().zip(path) {
        *to = *from as libc::c_char;
    }
    let len = std::mem::size_of::<libc::sockaddr_un>() as libc::socklen_t;
    loop {
        // SAFETY: `addr` is a filled sockaddr_un of `len` bytes.
        if unsafe { libc::connect(stream.as_raw_fd(), (&raw const addr).cast(), len) } == 0 {
            return Ok(stream);
        }
        let error = io::Error::last_os_error();
        match error.raw_os_error() {
            Some(libc::EINTR) => {}
            // Linux: the journal's backlog is full. Again shortly.
            Some(libc::EAGAIN) => {
                let left = deadline.saturating_duration_since(Instant::now());
                if left.is_zero() {
                    return Err(io::Error::new(io::ErrorKind::TimedOut, "the journal didn't take the connection in time"));
                }
                std::thread::sleep(RETRY.min(left));
            }
            // Elsewhere a pending connect completes in the background.
            Some(libc::EINPROGRESS) => {
                wait_writable(&stream, deadline)?;
                return match stream.take_error()? {
                    Some(error) => Err(error),
                    None => Ok(stream),
                };
            }
            _ => return Err(error),
        }
    }
}

/// Waits until `stream` takes more bytes, until `deadline`.
fn wait_writable(stream: &UnixStream, deadline: Instant) -> io::Result<()> {
    loop {
        let left = deadline.saturating_duration_since(Instant::now());
        if left.is_zero() {
            return Err(io::Error::new(io::ErrorKind::TimedOut, "the journal didn't take the stream in time"));
        }
        let mut fds = libc::pollfd { fd: stream.as_raw_fd(), events: libc::POLLOUT, revents: 0 };
        let ms = libc::c_int::try_from(left.as_millis().max(1)).unwrap_or(libc::c_int::MAX);
        // SAFETY: one pollfd that lives across the call.
        match unsafe { libc::poll(&raw mut fds, 1, ms) } {
            n if n > 0 => return Ok(()),
            0 => {}
            _ => {
                let error = io::Error::last_os_error();
                if error.kind() != io::ErrorKind::Interrupted {
                    return Err(error);
                }
            }
        }
    }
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

    /// The stream the session writes to blocks like a service's stdout:
    /// programs never see `EAGAIN` on stdout or stderr.
    #[test]
    fn the_open_stream_blocks() {
        let dir = tempfile::tempdir().unwrap();
        let socket = dir.path().join("stdout");
        let _listener = UnixListener::bind(&socket).unwrap();
        let client = stream(&socket, SESSION_IDENTIFIER, PRIORITY).unwrap();
        // SAFETY: F_GETFL on an fd the test owns.
        let flags = unsafe { libc::fcntl(client.as_raw_fd(), libc::F_GETFL) };
        assert_eq!(flags & libc::O_NONBLOCK, 0);
    }

    /// A journal that never takes the connection (its backlog full and
    /// nothing accepting) is given up on in time: the login goes on.
    #[cfg(target_os = "linux")]
    #[test]
    fn a_stuck_journal_never_holds_up_the_login() {
        let dir = tempfile::tempdir().unwrap();
        let socket = dir.path().join("stdout");
        let listener = UnixListener::bind(&socket).unwrap();
        // SAFETY: listen(2) on the test's own socket: a backlog of one.
        assert_eq!(unsafe { libc::listen(listener.as_raw_fd(), 0) }, 0);
        let limit = Duration::from_millis(150);
        let mut held = Vec::new();
        let stuck = loop {
            let started = Instant::now();
            match stream_within(&socket, SESSION_IDENTIFIER, PRIORITY, limit) {
                Ok(s) => held.push(s),
                Err(e) => break (e, started.elapsed()),
            }
            assert!(held.len() < 64, "the backlog never filled");
        };
        assert_eq!(stuck.0.kind(), io::ErrorKind::TimedOut, "{}", stuck.0);
        assert!((limit..limit * 10).contains(&stuck.1), "gave up after {:?}", stuck.1);
    }
}
