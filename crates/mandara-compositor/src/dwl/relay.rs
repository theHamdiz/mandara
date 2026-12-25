//! Keeps dwl's status lines flowing.
//!
//! `dwl -s mandara` gives Mandara a pipe on its standard input and writes
//! every change to it. Someone has to read that pipe for as long as dwl
//! runs: an older dwl stops until the lines are taken, and a newer one drops
//! what doesn't fit. The shell can't be that reader, because it is replaced
//! when Mandara restarts, updates or recovers from a crash. So the process
//! dwl started (the restart supervisor, or the shell itself when it runs
//! without one) calls [`claim_stdin`] first of all: one thread owns the
//! pipe until dwl closes it, keeps each output's latest state, and serves it
//! on a socket in the user's runtime directory. Every shell, and Studio,
//! connects there ([`Relay::connect`]), gets the whole state at once and
//! then each change. A reader that falls behind is let go and connects
//! again, so none of them can hold the pipe up.
//!
//! What goes over the socket is dwl's own status lines, which can't change
//! between the version of Mandara that is running and the one an update
//! brings.
//!
//! The standard input is dwl's only when it is a pipe whose other end the
//! process serving this Wayland display holds; any other input is left
//! alone.

use std::io::{Read as _, Write as _};
use std::os::fd::{AsFd, AsRawFd as _, OwnedFd, RawFd};
use std::os::unix::net::{UnixListener, UnixStream};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicI32, Ordering};

use anyhow::{Context as _, Result};
use rustix::event::{PollFd, PollFlags, poll};

use super::status::Status;
use crate::stream::{Pending, take_line};

/// The longest status line read: a window's title is the only long part.
const MAX_LINE: usize = 64 << 10;
/// Bytes read at a time.
const CHUNK: usize = 8 << 10;
/// Programs served at once.
const MAX_READERS: usize = 16;

/// The claimed pipe, for [`restore_stdin`]; -1 when there is none.
static CLAIMED: AtomicI32 = AtomicI32::new(-1);

/// Where the state for this Wayland display is served.
fn socket() -> Option<PathBuf> {
    let display = std::env::var_os("WAYLAND_DISPLAY")?;
    let display = Path::new(&display).file_name()?.to_str()?;
    Some(mandara_config::paths::ipc_socket().with_file_name(format!("mandara-dwl-{display}.sock")))
}

/// Takes over the standard input when it is dwl's status pipe, replacing it
/// with an empty one so nothing Mandara starts can read dwl's lines. Call it
/// once, before anything else is started. Whether it was dwl's.
pub fn claim_stdin() -> bool {
    if !is_dwl_pipe() {
        return false;
    }
    let started = socket().context("no Wayland display").and_then(|path| {
        let pipe = take_stdin()?;
        let fd = pipe.as_raw_fd();
        let listener = listen(&path);
        if let Err(err) = &listener {
            tracing::warn!("dwl: its status can't be shared at {}: {err:#}", path.display());
        }
        without_signals(|| {
            std::thread::Builder::new().name("dwl-status".into()).spawn(move || {
                serve(pipe.into(), listener.ok());
                CLAIMED.store(-1, Ordering::SeqCst);
                let _ = std::fs::remove_file(path);
            })
        })?;
        CLAIMED.store(fd, Ordering::SeqCst);
        Ok(())
    });
    if let Err(err) = &started {
        tracing::warn!("dwl: reading its status: {err:#}");
    }
    started.is_ok()
}

/// Puts dwl's pipe back on the standard input, for a program about to
/// replace this process (a restart without the supervisor), which claims it
/// again.
pub fn restore_stdin() {
    let fd = CLAIMED.load(Ordering::SeqCst);
    if fd >= 0 {
        // SAFETY: dup2(2) on a descriptor the reader thread keeps open.
        unsafe { libc::dup2(fd, libc::STDIN_FILENO) };
    }
}

/// Runs `spawn` with every signal blocked, so the thread it starts leaves
/// them all to the threads that wait for them (the supervisor's).
fn without_signals<T>(spawn: impl FnOnce() -> T) -> T {
    // SAFETY: the sets are filled by the calls that take them, and this
    // thread's mask is put back as it was.
    unsafe {
        let (mut all, mut before) = (std::mem::zeroed::<libc::sigset_t>(), std::mem::zeroed::<libc::sigset_t>());
        libc::sigfillset(&mut all);
        libc::pthread_sigmask(libc::SIG_SETMASK, &all, &mut before);
        let started = spawn();
        libc::pthread_sigmask(libc::SIG_SETMASK, &before, std::ptr::null_mut());
        started
    }
}

/// Moves the standard input to a descriptor of its own (closed in programs
/// started later) and leaves `/dev/null` in its place.
fn take_stdin() -> Result<OwnedFd> {
    let pipe = std::io::stdin().as_fd().try_clone_to_owned()?;
    let null = std::fs::File::open("/dev/null")?;
    // SAFETY: both descriptors are open; dup2(2) replaces the standard input.
    if unsafe { libc::dup2(null.as_raw_fd(), libc::STDIN_FILENO) } < 0 {
        return Err(std::io::Error::last_os_error().into());
    }
    Ok(pipe)
}

/// The inode of the pipe on `fd`; `None` when it isn't one.
fn pipe_inode(fd: RawFd) -> Option<u64> {
    let mut stat = std::mem::MaybeUninit::<libc::stat>::uninit();
    // SAFETY: fstat(2) fills the whole struct when it succeeds.
    let stat = unsafe {
        if libc::fstat(fd, stat.as_mut_ptr()) != 0 {
            return None;
        }
        stat.assume_init()
    };
    (stat.st_mode & libc::S_IFMT == libc::S_IFIFO).then_some(stat.st_ino)
}

/// Whether the standard input is a pipe from the dwl serving this display.
#[cfg(target_os = "linux")]
fn is_dwl_pipe() -> bool {
    use crate::model::CompositorKind;
    let Some(inode) = pipe_inode(libc::STDIN_FILENO) else { return false };
    let Some(server) = crate::display_server_pid() else { return false };
    // Another compositor may start programs the same way (MangoWM does); a
    // renamed dwl still counts.
    let kind = std::fs::read_to_string(format!("/proc/{server}/comm")).ok().and_then(|name| crate::kind_of_process(name.trim()));
    matches!(kind, None | Some(CompositorKind::Dwl)) && holds_pipe(server, inode)
}

/// Without `/proc`, a pipe in a session that calls itself dwl.
#[cfg(not(target_os = "linux"))]
fn is_dwl_pipe() -> bool {
    pipe_inode(libc::STDIN_FILENO).is_some() && crate::detect_from(|name| std::env::var_os(name)) == Some(crate::model::CompositorKind::Dwl)
}

/// Whether process `pid` has the pipe `inode` open.
#[cfg(target_os = "linux")]
fn holds_pipe(pid: u32, inode: u64) -> bool {
    let name = format!("pipe:[{inode}]");
    std::fs::read_dir(format!("/proc/{pid}/fd")).into_iter().flatten().flatten().any(|fd| std::fs::read_link(fd.path()).is_ok_and(|to| to.as_os_str() == name.as_str()))
}

/// The socket at `path`, for this user only. What is there already was left
/// by an earlier session: only the process holding dwl's pipe comes here.
fn listen(path: &Path) -> Result<UnixListener> {
    use std::os::unix::fs::PermissionsExt as _;
    let _ = std::fs::remove_file(path);
    let listener = UnixListener::bind(path)?;
    std::fs::set_permissions(path, std::fs::Permissions::from_mode(0o600))?;
    listener.set_nonblocking(true)?;
    Ok(listener)
}

/// Reads `pipe` until dwl closes it, sharing its state on `listener`.
fn serve(mut pipe: std::fs::File, listener: Option<UnixListener>) {
    let mut status = Status::default();
    let mut pending = Pending::default();
    let mut readers: Vec<UnixStream> = Vec::new();
    let mut chunk = vec![0u8; CHUNK];
    loop {
        let (lines, joins, gone) = {
            let mut fds = Vec::with_capacity(2 + readers.len());
            fds.push(PollFd::new(&pipe, PollFlags::IN));
            // Readers send nothing: their end closing is all there is to see.
            fds.extend(readers.iter().map(|r| PollFd::new(r, PollFlags::empty())));
            fds.extend(listener.as_ref().map(|l| PollFd::new(l, PollFlags::IN)));
            match poll(&mut fds, None) {
                Ok(_) => {}
                Err(rustix::io::Errno::INTR) => continue,
                Err(err) => {
                    tracing::warn!("dwl: waiting for its status: {err}");
                    return;
                }
            }
            let gone: Vec<bool> = fds[1..=readers.len()].iter().map(|fd| !fd.revents().is_empty()).collect();
            let joins = fds.get(1 + readers.len()).is_some_and(|fd| !fd.revents().is_empty());
            (!fds[0].revents().is_empty(), joins, gone)
        };
        let mut gone = gone.into_iter();
        readers.retain(|_| !gone.next().unwrap_or_default());
        if lines {
            match pipe.read(&mut chunk) {
                Ok(0) => return,
                Ok(n) => pending.bytes.extend_from_slice(&chunk[..n]),
                Err(err) if err.kind() == std::io::ErrorKind::Interrupted => continue,
                Err(err) => {
                    tracing::warn!("dwl: reading its status: {err}");
                    return;
                }
            }
            // Everything that arrived together, then one update.
            let mut changed: Vec<String> = Vec::new();
            while let Some(line) = take_line(&mut pending, MAX_LINE) {
                if let Some(output) = status.line(&line)
                    && !changed.iter().any(|c| c == output)
                {
                    changed.push(output.to_string());
                }
            }
            let update: String = changed.iter().filter_map(|output| status.block(output)).collect();
            if !update.is_empty() {
                readers.retain_mut(|reader| reader.write_all(update.as_bytes()).is_ok());
            }
        }
        if joins && let Some(Ok((mut reader, _))) = listener.as_ref().map(UnixListener::accept) {
            let all: String = status.outputs().filter_map(|output| status.block(output)).collect();
            if readers.len() < MAX_READERS && reader.set_nonblocking(true).is_ok() && reader.write_all(all.as_bytes()).is_ok() {
                readers.push(reader);
            }
        }
    }
}

/// A connection to the process that reads dwl's pipe.
pub struct Relay {
    stream: UnixStream,
    pending: Pending,
    pub status: Status,
}

impl Relay {
    /// `None` when Mandara wasn't started by dwl.
    pub fn connect() -> Option<Self> {
        Self::connect_to(&socket()?)
    }

    fn connect_to(path: &Path) -> Option<Self> {
        let stream = UnixStream::connect(path).ok()?;
        stream.set_nonblocking(true).ok()?;
        Some(Self { stream, pending: Pending::default(), status: Status::default() })
    }

    /// Takes in what has arrived; whether it changed anything. An error once
    /// the other end is gone.
    pub fn read(&mut self) -> Result<bool> {
        let mut chunk = [0u8; 4096];
        let mut changed = false;
        loop {
            match self.stream.read(&mut chunk) {
                Ok(0) => anyhow::bail!("dwl's status ended"),
                Ok(n) => self.pending.bytes.extend_from_slice(&chunk[..n]),
                Err(err) if err.kind() == std::io::ErrorKind::WouldBlock => return Ok(changed),
                Err(err) if err.kind() == std::io::ErrorKind::Interrupted => {}
                Err(err) => return Err(err.into()),
            }
            while let Some(line) = take_line(&mut self.pending, MAX_LINE) {
                changed |= self.status.line(&line).is_some();
            }
        }
    }
}

impl AsFd for Relay {
    fn as_fd(&self) -> std::os::fd::BorrowedFd<'_> {
        self.stream.as_fd()
    }
}

#[cfg(test)]
mod tests;
