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
//! The standard input is dwl's only when it is a pipe the process serving
//! this Wayland display writes to; any other input is left alone, and so is
//! the socket of a reader that is still there. Where the writer can't be
//! looked up (FreeBSD), it is a pipe in a dwl session without a terminal,
//! as dwl starts its program: a pipeline typed in a terminal is never taken.

use std::io::{PipeReader, PipeWriter, Read as _, Seek as _, Write as _};
use std::os::fd::{AsFd, AsRawFd as _, FromRawFd as _, OwnedFd, RawFd};
use std::os::unix::ffi::OsStrExt as _;
use std::os::unix::net::{UnixListener, UnixStream};
use std::path::{Path, PathBuf};
use std::sync::{Mutex, PoisonError};
use std::time::{Duration, Instant};

use anyhow::Result;
use rustix::event::{PollFd, PollFlags, Timespec, poll};

use super::status::Status;
use crate::stream::{Pending, take_line};

/// The longest status line read: a window's title is the only long part.
const MAX_LINE: usize = 64 << 10;
/// Bytes read at a time.
const CHUNK: usize = 8 << 10;
/// Programs served at once.
const MAX_READERS: usize = 16;

/// How long new readers wait after one couldn't be taken in (no file
/// descriptors left): it stays in line, so waiting for it would not wait.
const ACCEPT_PAUSE: Duration = Duration::from_secs(1);
/// Names the file with the state a restarting Mandara leaves for the one
/// taking its place: `<process id>:<descriptor>`. The id stays the same
/// across the replacement, so no program started later mistakes it for its
/// own.
const STATE_VAR: &str = "MANDARA_DWL_STATE";
/// The most read of that file: far past every output's longest state.
const MAX_STATE: u64 = 1 << 20;

/// The thread reading the claimed pipe, for [`replace_process`].
static READER: Mutex<Option<Reader>> = Mutex::new(None);

struct Reader {
    /// A byte, or closing it, stops the thread.
    stop: PipeWriter,
    /// Gives back what it was reading, unless dwl is gone.
    thread: std::thread::JoinHandle<Option<Feed>>,
}

/// Where the state for this Wayland display is served.
fn socket() -> Option<PathBuf> {
    let name = socket_name(Path::new(&std::env::var_os("WAYLAND_DISPLAY")?), std::env::var_os("XDG_RUNTIME_DIR").as_deref().map(Path::new))?;
    Some(mandara_config::paths::ipc_socket().with_file_name(name))
}

/// The socket's name for `display`: the display's own, or, for one outside
/// the user's `runtime` directory, a number made from its whole path (two
/// such displays may have the same name).
fn socket_name(display: &Path, runtime: Option<&Path>) -> Option<String> {
    let name = display.file_name()?.to_str()?;
    if display.is_relative() || display.parent() == runtime {
        return Some(format!("mandara-dwl-{name}.sock"));
    }
    // FNV-1a: the same in every version of Mandara.
    let number = display.as_os_str().as_bytes().iter().fold(0xcbf2_9ce4_8422_2325_u64, |hash, byte| (hash ^ u64::from(*byte)).wrapping_mul(0x0100_0000_01b3));
    Some(format!("mandara-dwl-{number:016x}.sock"))
}

/// Takes over the standard input when it is dwl's status pipe, replacing it
/// with an empty one so nothing Mandara starts can read dwl's lines. Call it
/// once, before anything else is started. Whether it was dwl's.
pub fn claim_stdin() -> bool {
    let input = standard_input();
    if input == Input::Other {
        return false;
    }
    let Some(path) = socket() else { return false };
    // Another reader already has dwl's pipe, so this can't be it.
    if input == Input::Likely && answers(&path) {
        return false;
    }
    // The thread first: without one, the pipe stays where it is.
    let started = Starting::new().and_then(|starting| {
        let pipe = take_stdin()?;
        let listener = listen(&path);
        if let Err(err) = &listener {
            tracing::warn!("dwl: its status can't be shared at {}: {err:#}", path.display());
        }
        let mut feed = Feed::new(pipe.into(), listener.ok().map(|listener| (listener, path)));
        if let Some(state) = left_state() {
            feed.restore(&state);
        }
        starting.read(feed);
        Ok(())
    });
    if let Err(err) = &started {
        tracing::warn!("dwl: reading its status: {err:#}");
    }
    started.is_ok()
}

/// The reading thread, waiting for its pipe.
struct Starting {
    reader: Reader,
    give: std::sync::mpsc::Sender<Feed>,
}

impl Starting {
    fn new() -> Result<Self> {
        let (stopped, stop) = std::io::pipe()?;
        let (give, given) = std::sync::mpsc::channel();
        // Never given one, it ends.
        let read = move || given.recv().ok().and_then(|feed| serve(feed, &stopped));
        let thread = without_signals(|| std::thread::Builder::new().name("dwl-status".into()).spawn(read))?;
        Ok(Self { reader: Reader { stop, thread }, give })
    }

    fn read(self, feed: Feed) {
        // The thread waits for it.
        let _ = self.give.send(feed);
        *READER.lock().unwrap_or_else(PoisonError::into_inner) = Some(self.reader);
    }
}

/// Replaces this process with `command` (a restart without the supervisor),
/// handing over dwl's pipe and what it last said, which dwl wouldn't repeat
/// before something changes. Only returns when that failed, or when the
/// status couldn't be handed over; the pipe is then read here as before.
pub fn replace_process(mut command: std::process::Command) -> std::io::Error {
    use std::os::unix::process::CommandExt as _;
    let mut current = READER.lock().unwrap_or_else(PoisonError::into_inner);
    if current.is_none() {
        return command.exec();
    }
    // What reading on takes, before the reading stops: afterwards there may
    // be no descriptor or thread left for it.
    let (starting, null) = match Starting::new().and_then(|starting| Ok((starting, std::fs::File::open("/dev/null")?))) {
        Ok(ready) => ready,
        Err(err) => return std::io::Error::other(err),
    };
    // Nothing is read from here on: the lines still in the pipe are the next
    // process's.
    let feed = current.take().and_then(|mut reader| {
        let _ = reader.stop.write_all(&[1]);
        reader.thread.join().ok().flatten()
    });
    drop(current);
    let Some(feed) = feed else { return command.exec() };
    // Open until the process is replaced.
    let state = feed.write_down().map_err(std::io::Error::other);
    let failed = match state.and_then(|state| Ok((state, feed.pipe.try_clone()?))) {
        Ok((state, pipe)) => command.env(STATE_VAR, format!("{}:{}", std::process::id(), state.as_raw_fd())).stdin(pipe).exec(),
        Err(err) => err,
    };
    if let Err(err) = set_stdin(&null) {
        tracing::warn!("dwl: programs started from here can read its status: {err}");
    }
    starting.read(feed);
    failed
}

/// What a process replaced by this one left for it ([`replace_process`]).
fn left_state() -> Option<Vec<u8>> {
    let value = std::env::var(STATE_VAR).ok()?;
    let (pid, fd) = value.split_once(':')?;
    let fd: RawFd = fd.parse().ok().filter(|fd| *fd > libc::STDERR_FILENO)?;
    if pid.parse() != Ok(std::process::id()) || file_kind(fd)?.0 != libc::S_IFREG {
        return None;
    }
    // SAFETY: the open descriptor was left for this process, and nothing
    // else here knows of it.
    let file = unsafe { std::fs::File::from_raw_fd(fd) };
    let mut state = Vec::new();
    file.take(MAX_STATE).read_to_end(&mut state).ok()?;
    Some(state)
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
    set_stdin(&std::fs::File::open("/dev/null")?)?;
    Ok(pipe)
}

fn set_stdin(file: &std::fs::File) -> std::io::Result<()> {
    // SAFETY: both descriptors are open; dup2(2) replaces the standard input.
    if unsafe { libc::dup2(file.as_raw_fd(), libc::STDIN_FILENO) } < 0 {
        return Err(std::io::Error::last_os_error());
    }
    Ok(())
}

/// The kind of file open as `fd` (its `S_IFMT` bits) and its inode.
fn file_kind(fd: RawFd) -> Option<(libc::mode_t, u64)> {
    let mut stat = std::mem::MaybeUninit::<libc::stat>::uninit();
    // SAFETY: fstat(2) fills the whole struct when it succeeds.
    let stat = unsafe {
        if libc::fstat(fd, stat.as_mut_ptr()) != 0 {
            return None;
        }
        stat.assume_init()
    };
    Some((stat.st_mode & libc::S_IFMT, stat.st_ino))
}

/// The inode of the pipe on `fd`; `None` when it isn't one.
fn pipe_inode(fd: RawFd) -> Option<u64> {
    file_kind(fd).filter(|(kind, _)| *kind == libc::S_IFIFO).map(|(_, inode)| inode)
}

/// Whose the standard input is.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Input {
    /// The status pipe of the dwl serving this display (seen in `/proc`).
    #[cfg(target_os = "linux")]
    Dwl,
    /// A pipe in a dwl session, whose other end can't be looked up.
    Likely,
    Other,
}

#[cfg(target_os = "linux")]
fn standard_input() -> Input {
    let Some(inode) = pipe_inode(libc::STDIN_FILENO) else { return Input::Other };
    let Some(server) = crate::display_server_pid() else { return Input::Other };
    let kind = std::fs::read_to_string(format!("/proc/{server}/comm")).ok().and_then(|name| crate::kind_of_process(name.trim()));
    whose(kind, writes_pipe(server, inode), has_terminal())
}

/// Whether this process belongs to a terminal. dwl starts its program in a
/// session of its own, which has none.
fn has_terminal() -> bool {
    std::fs::File::open("/dev/tty").is_ok()
}

/// Another compositor may start programs the same way (MangoWM does); a
/// renamed dwl still counts, once it is seen to write the pipe.
#[cfg(target_os = "linux")]
fn whose(server: Option<crate::model::CompositorKind>, writes: Option<bool>, terminal: bool) -> Input {
    use crate::model::CompositorKind;
    match (server, writes) {
        (None | Some(CompositorKind::Dwl), Some(true)) => Input::Dwl,
        // A dwl allowed more than its user (a file capability, say) keeps
        // its descriptors to itself.
        (Some(CompositorKind::Dwl), None) if !terminal => Input::Likely,
        _ => Input::Other,
    }
}

/// Without `/proc`, a pipe in a session that calls itself dwl, away from
/// any terminal.
#[cfg(not(target_os = "linux"))]
fn standard_input() -> Input {
    let dwl = pipe_inode(libc::STDIN_FILENO).is_some() && !has_terminal() && crate::detect_from(|name| std::env::var_os(name)) == Some(crate::model::CompositorKind::Dwl);
    if dwl { Input::Likely } else { Input::Other }
}

/// Whether process `pid` has the pipe `inode` open for writing; `None` when
/// this user may not know. What a dwl shortcut starts has dwl's own standard
/// input, and dwl holds the reading end of that.
#[cfg(target_os = "linux")]
fn writes_pipe(pid: u32, inode: u64) -> Option<bool> {
    let name = format!("pipe:[{inode}]");
    let open = match std::fs::read_dir(format!("/proc/{pid}/fd")) {
        Ok(open) => open,
        Err(err) if err.kind() == std::io::ErrorKind::PermissionDenied => return None,
        Err(_) => return Some(false),
    };
    let writes = |fd: &std::ffi::OsStr| {
        let info = std::fs::read_to_string(Path::new(&format!("/proc/{pid}/fdinfo")).join(fd)).unwrap_or_default();
        let flags = info.lines().find_map(|line| line.strip_prefix("flags:")).and_then(|flags| i32::from_str_radix(flags.trim(), 8).ok());
        flags.is_some_and(|flags| flags & libc::O_ACCMODE != libc::O_RDONLY)
    };
    Some(open.flatten().any(|fd| std::fs::read_link(fd.path()).is_ok_and(|to| to.as_os_str() == name.as_str()) && writes(&fd.file_name())))
}

/// Whether a process serves the socket at `path`. Never waits, however busy
/// it is.
fn answers(path: &Path) -> bool {
    use rustix::io::Errno;
    use rustix::net::{AddressFamily, SocketAddrUnix, SocketFlags, SocketType, connect, socket_with};
    let Ok(address) = SocketAddrUnix::new(path) else { return false };
    let Ok(socket) = socket_with(AddressFamily::UNIX, SocketType::STREAM, SocketFlags::NONBLOCK | SocketFlags::CLOEXEC, None) else { return false };
    !matches!(connect(&socket, &address), Err(Errno::CONNREFUSED | Errno::NOENT))
}

/// The socket at `path`, for this user only. One left by an earlier session
/// is replaced; one that is still served is not.
fn listen(path: &Path) -> Result<UnixListener> {
    use std::os::unix::fs::PermissionsExt as _;
    if answers(path) {
        anyhow::bail!("another process already shares it");
    }
    let _ = std::fs::remove_file(path);
    let listener = UnixListener::bind(path)?;
    std::fs::set_permissions(path, std::fs::Permissions::from_mode(0o600))?;
    listener.set_nonblocking(true)?;
    Ok(listener)
}

/// dwl's pipe, and what it has said.
struct Feed {
    pipe: std::fs::File,
    /// Where the state is shared.
    shared: Option<(UnixListener, PathBuf)>,
    status: Status,
    /// Read, but not a whole line yet.
    pending: Pending,
}

impl Feed {
    fn new(pipe: std::fs::File, shared: Option<(UnixListener, PathBuf)>) -> Self {
        Self { pipe, shared, status: Status::default(), pending: Pending::default() }
    }

    /// A nameless file with everything read so far, open in the process that
    /// replaces this one.
    fn write_down(&self) -> Result<std::fs::File> {
        use rustix::fs::{MemfdFlags, memfd_create};
        let mut file = std::fs::File::from(memfd_create("mandara-dwl", MemfdFlags::empty())?);
        file.write_all(self.status.lines().as_bytes())?;
        file.write_all(&self.pending.bytes)?;
        file.rewind()?;
        Ok(file)
    }

    /// Takes in what [`Self::write_down`] wrote.
    fn restore(&mut self, state: &[u8]) {
        self.pending.bytes.extend_from_slice(state);
        self.take_lines();
    }

    /// Takes in the whole lines read; the outputs that changed.
    fn take_lines(&mut self) -> Vec<String> {
        let mut changed: Vec<String> = Vec::new();
        while let Some(line) = take_line(&mut self.pending, MAX_LINE) {
            if let Some(output) = self.status.line(&line)
                && !changed.iter().any(|c| c == output)
            {
                changed.push(output.to_string());
            }
        }
        changed
    }
}

/// Reads dwl's pipe until dwl closes it (`None`) or `stop` is written to or
/// closed, sharing its state meanwhile.
fn serve(mut feed: Feed, stop: &PipeReader) -> Option<Feed> {
    let stopped = follow(&mut feed, stop);
    if stopped {
        return Some(feed);
    }
    if let Some((_, path)) = &feed.shared {
        let _ = std::fs::remove_file(path);
    }
    None
}

/// The loop of [`serve`]; whether it was stopped.
fn follow(feed: &mut Feed, stop: &PipeReader) -> bool {
    let mut readers: Vec<UnixStream> = Vec::new();
    let mut chunk = vec![0u8; CHUNK];
    let mut paused_until: Option<Instant> = None;
    loop {
        let pause = paused_until.map(|until| until.saturating_duration_since(Instant::now())).filter(|left| !left.is_zero());
        let (stopped, lines, joins, gone) = {
            let mut fds = Vec::with_capacity(3 + readers.len());
            fds.push(PollFd::new(stop, PollFlags::IN));
            fds.push(PollFd::new(&feed.pipe, PollFlags::IN));
            // Readers send nothing: their end closing is all there is to see.
            fds.extend(readers.iter().map(|r| PollFd::new(r, PollFlags::empty())));
            fds.extend(feed.shared.as_ref().filter(|_| pause.is_none()).map(|(l, _)| PollFd::new(l, PollFlags::IN)));
            let timeout = pause.map(|left| Timespec { tv_sec: left.as_secs() as i64, tv_nsec: i64::from(left.subsec_nanos()) });
            match poll(&mut fds, timeout.as_ref()) {
                Ok(_) => {}
                Err(rustix::io::Errno::INTR) => continue,
                Err(err) => {
                    tracing::warn!("dwl: waiting for its status: {err}");
                    return false;
                }
            }
            let ready = |fd: &PollFd| !fd.revents().is_empty();
            let gone: Vec<bool> = fds[2..2 + readers.len()].iter().map(ready).collect();
            (ready(&fds[0]), ready(&fds[1]), fds.get(2 + readers.len()).is_some_and(ready), gone)
        };
        if stopped {
            return true;
        }
        let mut gone = gone.into_iter();
        readers.retain(|_| !gone.next().unwrap_or_default());
        if lines {
            match feed.pipe.read(&mut chunk) {
                Ok(0) => return false,
                Ok(n) => feed.pending.bytes.extend_from_slice(&chunk[..n]),
                Err(err) if err.kind() == std::io::ErrorKind::Interrupted => continue,
                Err(err) => {
                    tracing::warn!("dwl: reading its status: {err}");
                    return false;
                }
            }
            // Everything that arrived together, then one update.
            let changed = feed.take_lines();
            // One forgotten here may have been another there: readers get
            // them all, and forget the same one.
            let update = if feed.status.take_forgot() {
                feed.status.all()
            } else {
                changed.iter().filter_map(|output| feed.status.block(output)).collect()
            };
            if !update.is_empty() {
                let update = feed.status.seen() + &update;
                readers.retain_mut(|reader| reader.write_all(update.as_bytes()).is_ok());
            }
        }
        if joins && let Some((listener, _)) = &feed.shared {
            match listener.accept() {
                Ok((mut reader, _)) => {
                    let all = feed.status.all();
                    if readers.len() < MAX_READERS && reader.set_nonblocking(true).is_ok() && reader.write_all(all.as_bytes()).is_ok() {
                        readers.push(reader);
                    }
                }
                Err(err) if matches!(err.kind(), std::io::ErrorKind::WouldBlock | std::io::ErrorKind::Interrupted | std::io::ErrorKind::ConnectionAborted) => {}
                Err(err) => {
                    tracing::warn!("dwl: a reader of its status can't connect: {err}");
                    paused_until = Some(Instant::now() + ACCEPT_PAUSE);
                }
            }
        }
    }
}

/// A connection to the process that reads dwl's pipe.
pub struct Relay {
    stream: UnixStream,
    pending: Pending,
    pub status: Status,
    /// The status changed since [`Self::read`] last said so.
    changed: bool,
}

impl Relay {
    /// `None` when Mandara wasn't started by dwl.
    pub fn connect() -> Option<Self> {
        Self::connect_to(&socket()?)
    }

    fn connect_to(path: &Path) -> Option<Self> {
        let stream = UnixStream::connect(path).ok()?;
        stream.set_nonblocking(true).ok()?;
        Some(Self { stream, pending: Pending::default(), status: Status::default(), changed: false })
    }

    /// Takes in what has arrived; whether it changed anything. An error once
    /// the other end is gone.
    pub fn read(&mut self) -> Result<bool> {
        let mut chunk = [0u8; 4096];
        // More tags may be all there is to it: a visit to a tag never used
        // before that was over when the update went out.
        let tags = self.status.highest_tag();
        loop {
            match self.stream.read(&mut chunk) {
                Ok(0) => anyhow::bail!("dwl's status ended"),
                Ok(n) => self.pending.bytes.extend_from_slice(&chunk[..n]),
                Err(err) if err.kind() == std::io::ErrorKind::WouldBlock => return Ok(std::mem::take(&mut self.changed)),
                Err(err) if err.kind() == std::io::ErrorKind::Interrupted => {}
                Err(err) => return Err(err.into()),
            }
            while let Some(line) = take_line(&mut self.pending, MAX_LINE) {
                self.changed |= self.status.line(&line).is_some();
            }
            self.changed |= self.status.highest_tag() != tags;
        }
    }
}

impl AsFd for Relay {
    fn as_fd(&self) -> std::os::fd::BorrowedFd<'_> {
        self.stream.as_fd()
    }
}

/// What reading a [`Follower`] brought.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Heard {
    Nothing,
    Changed,
    /// It ended, and wasn't found again.
    Lost,
}

/// A [`Relay`] that is looked for again when it ends: the process that serves
/// it is replaced when Mandara restarts without the supervisor. What dwl said
/// last counts until then.
pub struct Follower {
    path: PathBuf,
    relay: Option<Relay>,
    last: Status,
    /// Since it ended: when to look next, and the pause before that.
    retry: Option<(Instant, Duration)>,
}

impl Follower {
    /// `None` when Mandara wasn't started by dwl.
    pub fn connect() -> Option<Self> {
        Self::connect_to(socket()?)
    }

    fn connect_to(path: PathBuf) -> Option<Self> {
        let relay = Relay::connect_to(&path)?;
        Some(Self { path, relay: Some(relay), last: Status::default(), retry: None })
    }

    pub fn status(&self) -> &Status {
        self.relay.as_ref().map(|relay| &relay.status).filter(|status| status.knows_any()).unwrap_or(&self.last)
    }

    /// What to wait on for [`Self::read`]; `None` while it is away.
    pub fn relay(&self) -> Option<&Relay> {
        self.relay.as_ref()
    }

    /// How long until it is to be looked for with [`Self::read`]; `None`
    /// while it is there.
    pub fn retry_in(&self) -> Option<Duration> {
        self.retry.filter(|_| self.relay.is_none()).map(|(at, _)| at.saturating_duration_since(Instant::now()))
    }

    /// Takes in what has arrived, or looks for a relay that ended once that
    /// is due.
    pub fn read(&mut self) -> Heard {
        if self.relay.is_none() {
            if self.retry_in().is_some_and(|left| !left.is_zero()) {
                return Heard::Nothing;
            }
            self.relay = Relay::connect_to(&self.path);
        }
        match self.relay.as_mut().map(Relay::read) {
            Some(Ok(false)) => Heard::Nothing,
            Some(Ok(true)) => {
                self.retry = None;
                Heard::Changed
            }
            Some(Err(_)) | None => self.ended(),
        }
    }

    fn ended(&mut self) -> Heard {
        // Its last words may have come with its end.
        let mut changed = false;
        if let Some(relay) = self.relay.take().filter(|relay| relay.status.knows_any()) {
            changed = relay.changed;
            self.last = relay.status;
        }
        let pause = self.retry.map_or(crate::RECONNECT_DELAY, |(_, pause)| pause * 2);
        if pause > crate::stream::MAX_RECONNECT_DELAY {
            return Heard::Lost;
        }
        self.retry = Some((Instant::now() + pause, pause));
        if changed { Heard::Changed } else { Heard::Nothing }
    }
}

#[cfg(test)]
mod tests;
