//! Runs a first-party companion ([`mandara_version::companions`]) for one
//! request: the shell writes a JSON request on its input and closes it, and
//! the companion answers with newline-delimited JSON events on its output,
//! some of them followed by a raw payload of a size the event names (a
//! picture's pixels, so nothing is encoded twice). Its output is bounded
//! before anything is allocated for it, and the end of its error output is
//! kept for the failure message (a panic's own words, not just a signal).
//! The request is written in the same loop that reads the answer, a piece
//! at a time, so a companion that never reads it can't hold the caller past
//! a cancel or the deadline.
//!
//! The companion runs in its own process group and dies with the thread
//! that started it. However a run ends (done, cancelled, the deadline, a
//! malformed or oversized answer, an error in the caller's handler, the
//! caller going away), the whole group is killed and the companion reaped,
//! and unless it finished, [`Run::leftovers`] then sweeps what it left
//! half-written (its temporary names carry its pid). A cancelled or late
//! run still hands the caller every whole event the companion wrote before
//! it was stopped, so an event announcing a file before it is committed is
//! never lost to the race with the stop. Whatever a companion
//! starts runs in that group too: Boot look's pkexec is stopped with it
//! while it still waits for your approval. Once you approved, the root side
//! runs as root, out of the user's reach, and finishes on its own (it never
//! depends on anyone reading its output, and writes every file through a
//! scratch copy and a rename), so a stopped request never leaves a boot
//! configuration half-written.
//!
//! The wallpaper generator (`mandara-wallgen`) and Boot look
//! (`mandara-boot-look`) run through this; nothing of their rendering or
//! boot code is linked into the shell.

use std::io::{BufRead as _, Read as _, Write as _};
use std::os::fd::{AsFd, BorrowedFd};
use std::os::unix::process::CommandExt as _;
use std::path::{Path, PathBuf};
use std::process::{ChildStderr, Command, ExitStatus, Stdio};
use std::fs::File;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::{Duration, Instant};

use mandara_i18n::{tf, tr};
use mandara_version::companions::Companion;
use rustix::process::{Pid, Signal, WaitId, WaitIdOptions};

/// How often cancellation and the deadline are checked while the companion
/// is quiet (its output wakes the reader at once).
const WAKE: Duration = Duration::from_millis(10);
/// Read size from the companion's output.
const CHUNK: usize = 64 << 10;
/// How much of the end of the companion's error output is kept: enough
/// for a panic's message and the lines before it.
pub const STDERR_TAIL: usize = 4 << 10;
/// How much of that tail a failure message quotes (the log gets it all).
const QUOTED_TAIL: usize = 512;
/// Read size from the companion's error output (on the stack).
const ERR_CHUNK: usize = 4 << 10;
/// Most of the error output read in one go: a companion writing it faster
/// than it is read can't keep the reader from cancellation and the
/// deadline, which are checked between reads.
const ERR_DRAIN_BUDGET: usize = 4 * ERR_CHUNK;
/// Most of it read once the companion has exited, for its last words
/// (more than a pipe holds): something it started that still writes
/// there can't hold the caller either.
const ERR_FINAL_BUDGET: usize = 1 << 20;

/// What one message from the companion is.
pub enum Message<'a> {
    /// One JSON event (without its newline).
    Line(&'a [u8]),
    /// The raw payload the previous [`Message::Line`] announced.
    Payload(Vec<u8>),
}

/// How a run ended.
#[derive(Debug, PartialEq, Eq)]
pub enum Finish {
    /// The companion answered and exited successfully, even if a cancel
    /// landed after it finished: whether its result stays is the caller's
    /// call.
    Done,
    /// Cancelled: the companion was stopped and reaped, and
    /// [`Run::leftovers`] swept what it was writing.
    Cancelled,
    /// The deadline passed: stopped, reaped and swept like a cancel. What
    /// the companion started outside the user's reach (Boot look's root
    /// side once approved) may still be running: [`late_message`] is the
    /// usual way to say so.
    OutOfTime,
}

/// The message for a run that ended in [`Finish::OutOfTime`] (translated).
pub fn late_message(companion: &Companion) -> String {
    tf("{binary} took too long and was stopped", &[("binary", &companion.binary)])
}

/// One request to a companion.
pub struct Run<'a> {
    pub companion: &'static Companion,
    /// The executable ([`locate`]).
    pub program: &'a Path,
    /// Its arguments (the subcommand).
    pub args: &'a [&'a str],
    /// Written to its input, which is then closed.
    pub request: &'a [u8],
    /// Longest the whole run may take.
    pub deadline: Duration,
    /// Most bytes of output read, events and payloads together.
    pub max_output: usize,
    pub cancel: Option<&'a AtomicBool>,
    /// Called with the companion's pid once it and its group are gone,
    /// whenever the run did not end in [`Finish::Done`] (cancelled, the
    /// deadline, a failure, an error in the handler): removes what it left
    /// half-written.
    pub leftovers: Option<&'a dyn Fn(u32)>,
}

/// The Studio page a companion is installed from, for messages.
fn page(companion: &Companion) -> &'static str {
    match companion.id {
        "wallgen" => mandara_i18n::tk("Wallpaper → Generator"),
        "boot-look" => mandara_i18n::tk("Themes → Boot"),
        _ => mandara_i18n::tk("About"),
    }
}

/// The message shown when `companion` isn't installed (translated).
pub fn missing_message(companion: &Companion) -> String {
    tf("{title} needs its companion program, {binary}, which isn't installed. Install it in Studio → {page}, or with `mandara companion install {id}`.", &[("title", &tr(companion.title)), ("binary", &companion.binary), ("page", &tr(page(companion))), ("id", &companion.id)])
}

/// Where `companion` is, or why it can't run (not installed).
pub fn locate(companion: &'static Companion) -> Result<PathBuf, String> {
    crate::self_update::companions::locate(companion).filter(|path| path.is_file()).ok_or_else(|| missing_message(companion))
}

/// The companion's process group: killed and the companion reaped however
/// the run ends, then its leftovers swept unless it finished.
struct Group<'a> {
    child: std::process::Child,
    reaped: bool,
    done: bool,
    leftovers: Option<&'a dyn Fn(u32)>,
}

impl Group<'_> {
    fn pid(&self) -> Pid {
        Pid::from_child(&self.child)
    }

    /// Whether the companion exited, without reaping it: its pid, and so
    /// its group's id, stays reserved until [`Group::reap`].
    fn exited(&self) -> std::io::Result<bool> {
        Ok(rustix::process::waitid(WaitId::Pid(self.pid()), WaitIdOptions::EXITED | WaitIdOptions::NOHANG | WaitIdOptions::NOWAIT)?.is_some())
    }

    /// Kills whatever is left of the group, then reaps the companion. The
    /// group is signalled only while the companion is unreaped, so its id
    /// can't name anyone else's group.
    fn reap(&mut self) -> std::io::Result<ExitStatus> {
        if !self.reaped {
            let _ = rustix::process::kill_process_group(self.pid(), Signal::KILL);
            let _ = self.child.kill();
        }
        let status = self.child.wait();
        self.reaped = true;
        status
    }
}

impl Drop for Group<'_> {
    fn drop(&mut self) {
        if !self.reaped {
            let _ = self.reap();
        }
        if !self.done
            && let Some(sweep) = self.leftovers
        {
            sweep(self.child.id());
        }
    }
}

/// The end of the companion's error output, read whenever it has
/// something so a chatty companion never blocks on a full pipe.
struct Tail {
    pipe: Option<File>,
    bytes: Vec<u8>,
}

impl Tail {
    fn new(pipe: ChildStderr) -> std::io::Result<Self> {
        Self::from_pipe(File::from(std::os::fd::OwnedFd::from(pipe)))
    }

    fn from_pipe(pipe: File) -> std::io::Result<Self> {
        nonblocking(&pipe)?;
        Ok(Self { pipe: Some(pipe), bytes: Vec::new() })
    }

    fn fd(&self) -> Option<BorrowedFd<'_>> {
        self.pipe.as_ref().map(AsFd::as_fd)
    }

    /// Reads what is waiting, at most [`ERR_DRAIN_BUDGET`] bytes, keeping
    /// the last [`STDERR_TAIL`] bytes. What is left waits for the next
    /// call, so the caller gets back to its checks in bounded time however
    /// fast the companion writes.
    fn drain(&mut self) {
        self.drain_up_to(ERR_DRAIN_BUDGET);
    }

    /// [`Tail::drain`] with its own bound.
    fn drain_up_to(&mut self, budget: usize) {
        let Some(pipe) = self.pipe.as_mut() else { return };
        let mut chunk = [0u8; ERR_CHUNK];
        let mut read = 0;
        while read < budget {
            match pipe.read(&mut chunk) {
                Ok(0) => {
                    self.pipe = None;
                    return;
                }
                Ok(n) => {
                    read += n;
                    self.bytes.extend_from_slice(&chunk[..n]);
                    if self.bytes.len() > STDERR_TAIL {
                        self.bytes.drain(..self.bytes.len() - STDERR_TAIL);
                    }
                }
                Err(e) if e.kind() == std::io::ErrorKind::Interrupted => {}
                Err(e) if e.kind() == std::io::ErrorKind::WouldBlock => return,
                Err(_) => {
                    self.pipe = None;
                    return;
                }
            }
        }
    }

    /// `message`, followed by the end of what the companion said on its
    /// error output (all of it goes to the log).
    fn explain(&self, companion: &Companion, message: String) -> String {
        let text = String::from_utf8_lossy(&self.bytes);
        let text = text.trim();
        if text.is_empty() {
            return message;
        }
        tracing::warn!(companion = companion.binary, "{message}:\n{text}");
        let mut from = text.len().saturating_sub(QUOTED_TAIL);
        while !text.is_char_boundary(from) {
            from += 1;
        }
        format!("{message}: {}", &text[from..])
    }
}

fn nonblocking(fd: &impl AsFd) -> std::io::Result<()> {
    let flags = rustix::fs::fcntl_getfl(fd)?;
    rustix::fs::fcntl_setfl(fd, flags | rustix::fs::OFlags::NONBLOCK)?;
    Ok(())
}

/// The companion's answer as it arrives: events, and the payloads they
/// announce, handed to the caller whole.
struct Answer {
    line: Vec<u8>,
    payload: Option<(Vec<u8>, usize)>,
    /// Bytes read so far, events and payloads together.
    total: usize,
}

impl Answer {
    /// Takes `bytes` just read and passes every finished message to `on`.
    fn feed(&mut self, bytes: &[u8], r: &Run<'_>, on: &mut impl FnMut(Message<'_>) -> Result<Option<usize>, String>) -> Result<(), String> {
        let n = bytes.len();
        self.total += n;
        if self.total > r.max_output {
            return Err(tf("{binary} answered with more than expected", &[("binary", &r.companion.binary)]));
        }
        let mut used = 0;
        while used < n {
            let rest = &bytes[used..];
            if let Some((buf, want)) = self.payload.as_mut() {
                let take = (*want - buf.len()).min(rest.len());
                buf.extend_from_slice(&rest[..take]);
                used += take;
                if buf.len() == *want {
                    let (buf, _) = self.payload.take().unwrap_or_default();
                    on(Message::Payload(buf))?;
                }
                continue;
            }
            match rest.iter().position(|&b| b == b'\n') {
                Some(end) => {
                    self.line.extend_from_slice(&rest[..end]);
                    used += end + 1;
                    if let Some(size) = on(Message::Line(&self.line))? {
                        if size > r.max_output.saturating_sub(self.total.saturating_sub(n - used)) {
                            return Err(tf("{binary} answered with more than expected", &[("binary", &r.companion.binary)]));
                        }
                        if size == 0 {
                            on(Message::Payload(Vec::new()))?;
                        } else {
                            // Reserved once, filled straight from the pipe.
                            self.payload = Some((Vec::with_capacity(size), size));
                        }
                    }
                    self.line.clear();
                }
                None => {
                    self.line.extend_from_slice(rest);
                    used = n;
                }
            }
        }
        Ok(())
    }
}

/// The request on its way to the companion's input, written as far as the
/// pipe takes it each time round, then closed.
struct Outgoing<'a> {
    pipe: Option<std::process::ChildStdin>,
    rest: &'a [u8],
}

impl Outgoing<'_> {
    fn fd(&self) -> Option<BorrowedFd<'_>> {
        self.pipe.as_ref().map(AsFd::as_fd)
    }

    /// Writes what the pipe takes now. A companion that refuses the request
    /// closes its input early, which ends the sending.
    fn send(&mut self) -> Result<(), String> {
        let Some(pipe) = self.pipe.as_mut() else { return Ok(()) };
        while !self.rest.is_empty() {
            match pipe.write(self.rest) {
                Ok(0) => break,
                Ok(n) => self.rest = &self.rest[n..],
                Err(e) if e.kind() == std::io::ErrorKind::Interrupted => {}
                Err(e) if e.kind() == std::io::ErrorKind::WouldBlock => return Ok(()),
                Err(e) if e.kind() == std::io::ErrorKind::BrokenPipe => break,
                Err(e) => return Err(e.to_string()),
            }
        }
        // All of it (or the companion stopped reading): closed.
        self.pipe = None;
        Ok(())
    }
}

/// Stops a cancelled or late run: the group is killed and the companion
/// reaped, then the whole events it wrote before it died are still handed
/// to `on` (they are all in the pipe now; nothing that escaped the group
/// can make this wait). The caller's errors no longer matter here.
fn stop(group: &mut Group<'_>, output: &mut std::io::BufReader<std::process::ChildStdout>, answer: &mut Answer, r: &Run<'_>, on: &mut impl FnMut(Message<'_>) -> Result<Option<usize>, String>) {
    let _ = group.reap();
    loop {
        let n = match output.fill_buf() {
            Ok([]) => return,
            Ok(bytes) => {
                if answer.feed(bytes, r, on).is_err() {
                    return;
                }
                bytes.len()
            }
            Err(e) if e.kind() == std::io::ErrorKind::Interrupted => continue,
            Err(_) => return,
        };
        output.consume(n);
    }
}

/// Starts the companion, hands it the request and passes every message to
/// `on`. `on` returns `Some(n)` after a line that announces an `n`-byte
/// payload. Blocking: call on a background thread; the companion dies with
/// that thread.
pub fn run(r: Run<'_>, mut on: impl FnMut(Message<'_>) -> Result<Option<usize>, String>) -> Result<Finish, String> {
    let cancelled = || r.cancel.is_some_and(|c| c.load(Ordering::Acquire));
    let start = Instant::now();
    let late = || start.elapsed() >= r.deadline;
    let mut command = Command::new(r.program);
    // Its own group, so everything it starts is stopped with it.
    command.args(r.args).stdin(Stdio::piped()).stdout(Stdio::piped()).stderr(Stdio::piped()).process_group(0);
    let parent = std::process::id();
    // SAFETY: only async-signal-safe syscalls run between fork and exec.
    unsafe {
        command.pre_exec(move || crate::renderer_worker::parent_death_signal(libc::SIGKILL, parent));
    }
    let mut group = Group { child: command.spawn().map_err(|e| format!("{}: {e}", r.program.display()))?, reaped: false, done: false, leftovers: r.leftovers };
    let mut request = Outgoing { pipe: group.child.stdin.take(), rest: r.request };
    if let Some(pipe) = &request.pipe {
        nonblocking(pipe).map_err(|e| e.to_string())?;
    }
    let output = group.child.stdout.take().ok_or("missing companion output")?;
    nonblocking(&output).map_err(|e| e.to_string())?;
    let mut errors = Tail::new(group.child.stderr.take().ok_or("missing companion error output")?).map_err(|e| e.to_string())?;
    let mut output = std::io::BufReader::with_capacity(CHUNK, output);
    let mut answer = Answer { line: Vec::new(), payload: None, total: 0 };
    loop {
        if cancelled() {
            stop(&mut group, &mut output, &mut answer, &r, &mut on);
            return Ok(Finish::Cancelled);
        }
        if late() {
            stop(&mut group, &mut output, &mut answer, &r, &mut on);
            return Ok(Finish::OutOfTime);
        }
        request.send()?;
        let n = match output.fill_buf() {
            Ok([]) => break,
            Ok(bytes) => {
                answer.feed(bytes, &r, &mut on)?;
                bytes.len()
            }
            Err(e) if e.kind() == std::io::ErrorKind::WouldBlock => {
                wait(Some(output.get_ref().as_fd()), errors.fd(), request.fd());
                errors.drain();
                continue;
            }
            Err(e) if e.kind() == std::io::ErrorKind::Interrupted => continue,
            Err(e) => return Err(e.to_string()),
        };
        output.consume(n);
    }
    // Its output ended: it is exiting. Waiting for that stays cancellable
    // and within the deadline.
    drop(request);
    let status = loop {
        errors.drain();
        if group.exited().map_err(|e| e.to_string())? {
            break group.reap().map_err(|e| e.to_string())?;
        }
        if cancelled() {
            return Ok(Finish::Cancelled);
        }
        if late() {
            return Ok(Finish::OutOfTime);
        }
        wait(None, errors.fd(), None);
    };
    // What it wrote last (a panic's message).
    errors.drain_up_to(ERR_FINAL_BUDGET);
    if !answer.line.is_empty() || answer.payload.is_some() {
        return Err(errors.explain(r.companion, tf("{binary} stopped in the middle of its answer", &[("binary", &r.companion.binary)])));
    }
    if !status.success() {
        return Err(errors.explain(r.companion, tf("{binary} failed ({status})", &[("binary", &r.companion.binary), ("status", &status)])));
    }
    group.done = true;
    Ok(Finish::Done)
}

/// Waits until the companion's output or error output has something, or
/// its input takes more of the request (or [`WAKE`] passes).
fn wait(output: Option<BorrowedFd<'_>>, errors: Option<BorrowedFd<'_>>, input: Option<BorrowedFd<'_>>) {
    use rustix::event::{PollFd, PollFlags, Timespec, poll};
    let readable = PollFlags::IN | PollFlags::HUP | PollFlags::ERR;
    let Some(first) = output.or(errors).or(input) else {
        std::thread::sleep(WAKE);
        return;
    };
    let first_flags = if output.or(errors).is_some() { readable } else { PollFlags::OUT | PollFlags::ERR };
    // Polling one descriptor twice is harmless and keeps this off the heap.
    let mut fds = [
        PollFd::from_borrowed_fd(first, first_flags),
        PollFd::from_borrowed_fd(errors.unwrap_or(first), first_flags),
        match input {
            Some(fd) => PollFd::from_borrowed_fd(fd, PollFlags::OUT | PollFlags::ERR),
            None => PollFd::from_borrowed_fd(first, first_flags),
        },
    ];
    let timeout = Timespec { tv_sec: 0, tv_nsec: WAKE.as_nanos() as i64 };
    if poll(&mut fds, Some(&timeout)).is_err() {
        std::thread::sleep(WAKE);
    }
}

/// `name`'s parts when it is a hidden temporary file `.<inner>.tmp-<pid>`.
fn temporary(name: &str) -> Option<(&str, u32)> {
    let (inner, pid) = name.strip_prefix('.')?.rsplit_once(".tmp-")?;
    (!inner.is_empty() && !pid.is_empty() && pid.bytes().all(|b| b.is_ascii_digit())).then_some(())?;
    Some((inner, pid.parse().ok()?))
}

/// Removes what a stopped companion (`pid`) left half-written in `dir`:
/// hidden temporary files named `.<name>.tmp-<pid>`.
pub fn sweep_partial(dir: &Path, pid: u32) {
    sweep_temporary(dir, |_, owner| owner == pid);
}

/// Removes the hidden temporary files `.<name>.tmp-<pid>` in `dir` whose
/// process is gone (a companion that died with its caller, or a crash) and
/// whose `name` `ours` recognises. A live process's files are never
/// touched.
pub fn sweep_orphaned(dir: &Path, ours: impl Fn(&str) -> bool) {
    sweep_temporary(dir, |inner, owner| ours(inner) && gone(owner));
}

fn sweep_temporary(dir: &Path, pick: impl Fn(&str, u32) -> bool) {
    for entry in std::fs::read_dir(dir).into_iter().flatten().flatten() {
        let name = entry.file_name();
        if let Some((inner, owner)) = name.to_str().and_then(temporary)
            && pick(inner, owner)
            && entry.file_type().is_ok_and(|t| t.is_file())
        {
            let _ = std::fs::remove_file(entry.path());
        }
    }
}

/// Whether no process `pid` exists any more. A process this user can't
/// signal still exists.
pub fn gone(pid: u32) -> bool {
    let Some(pid) = i32::try_from(pid).ok().and_then(Pid::from_raw) else { return false };
    rustix::process::test_kill_process(pid) == Err(rustix::io::Errno::SRCH)
}

#[cfg(test)]
mod tests {
    use super::*;
    use mandara_version::companions::WALLGEN;

    /// The test that plays a companion ([`fixture`]).
    const FIXTURE: &str = "companion_run::tests::fixture";
    /// A fixture's first line: everything before it is the test harness's
    /// own banner and is skipped.
    const READY: &str = "fixture ready";

    /// This very test binary, started as the companion in `mode` (`dir`:
    /// where it writes files). The extra arguments are test filters that
    /// match nothing, which the fixture reads back.
    fn args(mode: &str, dir: Option<&Path>) -> Vec<String> {
        let mut args: Vec<String> = [FIXTURE, "--exact", "--ignored", "--nocapture", "--test-threads=1", "-q"].map(String::from).into();
        args.push(format!("fixture-mode={mode}"));
        args.extend(dir.map(|d| format!("fixture-dir={}", d.display())));
        args
    }

    fn arg(prefix: &str) -> Option<String> {
        std::env::args().find_map(|a| a.strip_prefix(prefix).map(String::from))
    }

    struct Collected {
        result: Result<Finish, String>,
        lines: Vec<String>,
        payloads: Vec<Vec<u8>>,
    }

    fn collect(mode: &str, dir: Option<&Path>, max: usize, cancel: Option<&AtomicBool>, deadline: Duration, leftovers: Option<&dyn Fn(u32)>) -> Collected {
        collect_with(mode, dir, b"{\"op\":\"x\"}", max, cancel, deadline, leftovers, &|| {})
    }

    /// [`collect`] with its own `request`; `on_ready` runs on the caller's
    /// thread when the fixture said it is ready.
    fn collect_with(mode: &str, dir: Option<&Path>, request: &[u8], max: usize, cancel: Option<&AtomicBool>, deadline: Duration, leftovers: Option<&dyn Fn(u32)>, on_ready: &dyn Fn()) -> Collected {
        let exe = std::env::current_exe().unwrap();
        let args = args(mode, dir);
        let args: Vec<&str> = args.iter().map(String::as_str).collect();
        let (mut lines, mut payloads, mut ready) = (Vec::new(), Vec::new(), false);
        let result = run(Run { companion: &WALLGEN, program: &exe, args: &args, request, deadline, max_output: max, cancel, leftovers }, |m| match m {
            Message::Line(l) => {
                let l = String::from_utf8_lossy(l).into_owned();
                if !ready {
                    ready = l == READY;
                    if ready {
                        on_ready();
                    }
                    return Ok(None);
                }
                let size = l.strip_prefix("payload ").and_then(|n| n.parse().ok());
                lines.push(l);
                Ok(size)
            }
            Message::Payload(p) => {
                payloads.push(p);
                Ok(None)
            }
        });
        Collected { result, lines, payloads }
    }

    fn quick(mode: &str) -> Collected {
        collect(mode, None, 1 << 20, None, Duration::from_secs(20), None)
    }

    /// Whether `pid` is gone or only a zombie waiting for its new parent.
    fn dead(pid: u32) -> bool {
        gone(pid) || std::fs::read_to_string(format!("/proc/{pid}/stat")).ok().and_then(|s| s.rsplit_once(") ").map(|(_, rest)| rest.starts_with('Z'))).unwrap_or(false)
    }

    fn eventually(what: &str, check: impl Fn() -> bool) {
        let start = Instant::now();
        while !check() {
            assert!(start.elapsed() < Duration::from_secs(10), "{what}");
            std::thread::sleep(Duration::from_millis(10));
        }
    }

    /// The companion each test starts: this binary, in a fixture mode.
    #[test]
    #[ignore = "a companion played by this test binary; the tests above start it"]
    fn fixture() {
        let Some(mode) = arg("fixture-mode=") else { return };
        let dir = arg("fixture-dir=").map(PathBuf::from);
        let mut request = String::new();
        // A sleeper never reads its input, nor does a deaf companion.
        let reads = !matches!(mode.as_str(), "sleeper" | "deaf");
        if reads {
            std::io::stdin().read_to_string(&mut request).unwrap();
        }
        let mut out = std::io::stdout().lock();
        let mut say = |bytes: &[u8]| {
            out.write_all(bytes).unwrap();
            out.flush().unwrap();
        };
        if reads {
            say(format!("{READY}\n").as_bytes());
        }
        let nap = || std::thread::sleep(Duration::from_secs(30));
        let code = match mode.as_str() {
            "echo" => {
                say(format!("got {request}\npayload 5\nab").as_bytes());
                std::thread::sleep(Duration::from_millis(50));
                say(b"cde");
                say(b"done\n");
                0
            }
            "count" => {
                say(format!("got {} bytes\n", request.len()).as_bytes());
                0
            }
            "announce" => {
                // Told the caller where it writes, after the caller saw
                // it was ready, then stopped before saying more.
                std::thread::sleep(Duration::from_millis(100));
                say(b"committing a.webp\n");
                nap();
                0
            }
            "flood" => loop {
                say(b"xxxxxxxxxxxxxxxxxxxxxxxxxxxxxxx\n");
            },
            "big-payload" => {
                say(b"payload 999999\n");
                0
            }
            "fail" => 3,
            "err-flood" => {
                // Error output as fast as it goes, never an answer.
                let mut err = std::io::stderr().lock();
                loop {
                    let _ = err.write_all(&[b'e'; 4096]);
                }
            }
            "err-flood-after" => {
                say(b"done\n");
                // Its output closed, its error output never stops.
                let null = std::fs::File::open("/dev/null").unwrap();
                // SAFETY: replaces this process's own standard output.
                unsafe { libc::dup2(std::os::fd::AsRawFd::as_raw_fd(&null), libc::STDOUT_FILENO) };
                let mut err = std::io::stderr().lock();
                loop {
                    let _ = err.write_all(&[b'e'; 4096]);
                }
            }
            "no-newline" => {
                say(b"no newline");
                0
            }
            "cut-payload" => {
                say(b"payload 10\nabc");
                0
            }
            "crash" => {
                // Far more than a pipe holds, then its last words.
                let mut err = std::io::stderr().lock();
                for _ in 0..4096 {
                    err.write_all(&[b'.'; 63]).unwrap();
                    err.write_all(b"\n").unwrap();
                }
                err.write_all("last words: the palette exploded ✗\n".as_bytes()).unwrap();
                101
            }
            "linger" => {
                say(b"done\n");
                // Its output closed, it keeps running.
                let null = std::fs::File::open("/dev/null").unwrap();
                // SAFETY: replaces this process's own standard output.
                unsafe { libc::dup2(std::os::fd::AsRawFd::as_raw_fd(&null), libc::STDOUT_FILENO) };
                nap();
                0
            }
            "group" => {
                let dir = dir.unwrap();
                // Something it started, as Boot look starts pkexec.
                let mut helper = Command::new(std::env::current_exe().unwrap()).args(args("sleeper", None)).stdin(Stdio::null()).stdout(Stdio::null()).stderr(Stdio::null()).spawn().unwrap();
                std::fs::write(dir.join(format!(".x.webp.tmp-{}", std::process::id())), b"half").unwrap();
                std::fs::write(dir.join("helper.tmp"), helper.id().to_string()).unwrap();
                std::fs::rename(dir.join("helper.tmp"), dir.join("helper")).unwrap();
                nap();
                // Only reached when nobody stopped the group.
                let _ = helper.kill();
                let _ = helper.wait();
                0
            }
            _ => {
                nap();
                0
            }
        };
        std::process::exit(code);
    }

    #[test]
    fn lines_and_payloads_arrive_in_order_and_the_request_is_delivered() {
        let c = quick("echo");
        assert_eq!(c.result.unwrap(), Finish::Done);
        assert_eq!(c.lines, ["got {\"op\":\"x\"}", "payload 5", "done"]);
        assert_eq!(c.payloads, [b"abcde".to_vec()]);
    }

    #[test]
    fn output_beyond_the_bound_is_refused_and_the_companion_stopped() {
        let c = collect("flood", None, 4096, None, Duration::from_secs(20), None);
        assert!(c.result.unwrap_err().contains("more than expected"));
        // A payload announced larger than what is left is refused before
        // anything is allocated for it.
        let c = collect("big-payload", None, 4096, None, Duration::from_secs(20), None);
        assert!(c.result.unwrap_err().contains("more than expected") && c.payloads.is_empty());
    }

    #[test]
    fn cancellation_and_the_deadline_kill_a_quiet_companion() {
        let cancel = AtomicBool::new(false);
        let started = Instant::now();
        std::thread::scope(|s| {
            s.spawn(|| {
                std::thread::sleep(Duration::from_millis(300));
                cancel.store(true, Ordering::Release);
            });
            let c = collect("quiet", None, 4096, Some(&cancel), Duration::from_secs(60), None);
            assert_eq!(c.result.unwrap(), Finish::Cancelled);
        });
        assert!(started.elapsed() < Duration::from_secs(10), "killed, not waited for");
        let c = collect("quiet", None, 4096, None, Duration::from_millis(500), None);
        assert_eq!(c.result.unwrap(), Finish::OutOfTime);
    }

    /// A request larger than the pipe holds, to a companion that never
    /// reads it, still stops at a cancel or the deadline; one that reads it
    /// gets all of it.
    #[test]
    fn a_companion_that_never_reads_its_request_cannot_hold_the_caller() {
        let request = vec![b'x'; 1 << 20];
        let cancel = AtomicBool::new(false);
        let started = Instant::now();
        std::thread::scope(|s| {
            s.spawn(|| {
                std::thread::sleep(Duration::from_millis(300));
                cancel.store(true, Ordering::Release);
            });
            let c = collect_with("deaf", None, &request, 4096, Some(&cancel), Duration::from_secs(60), None, &|| {});
            assert_eq!(c.result.unwrap(), Finish::Cancelled);
        });
        assert!(started.elapsed() < Duration::from_secs(10), "cancelled while sending: {:?}", started.elapsed());
        let started = Instant::now();
        let c = collect_with("deaf", None, &request, 4096, None, Duration::from_millis(500), None, &|| {});
        assert_eq!(c.result.unwrap(), Finish::OutOfTime);
        assert!(started.elapsed() < Duration::from_secs(10), "stopped at the deadline while sending: {:?}", started.elapsed());
        let c = collect_with("count", None, &request, 4096, None, Duration::from_secs(20), None, &|| {});
        assert_eq!(c.result.unwrap(), Finish::Done);
        assert_eq!(c.lines, [format!("got {} bytes", 1 << 20)]);
    }

    /// An event written just before a cancel landed reaches the caller,
    /// even when the stop came before the caller read it.
    #[test]
    fn events_written_before_a_stop_still_reach_the_caller() {
        let cancel = AtomicBool::new(false);
        let c = collect_with("announce", None, b"{}", 4096, Some(&cancel), Duration::from_secs(60), None, &|| {
            cancel.store(true, Ordering::Release);
            // The fixture writes its announcement meanwhile.
            std::thread::sleep(Duration::from_millis(400));
        });
        assert_eq!(c.result.unwrap(), Finish::Cancelled);
        assert_eq!(c.lines, ["committing a.webp"]);
    }

    /// After its output closed, waiting for the companion to exit still
    /// honours the deadline and cancellation.
    #[test]
    fn a_companion_lingering_after_its_answer_is_stopped() {
        let started = Instant::now();
        let c = collect("linger", None, 4096, None, Duration::from_millis(700), None);
        assert_eq!(c.lines, ["done"]);
        assert_eq!(c.result.unwrap(), Finish::OutOfTime);
        assert!(started.elapsed() < Duration::from_secs(10), "{:?}", started.elapsed());
        let cancel = AtomicBool::new(false);
        std::thread::scope(|s| {
            s.spawn(|| {
                std::thread::sleep(Duration::from_millis(500));
                cancel.store(true, Ordering::Release);
            });
            let c = collect("linger", None, 4096, Some(&cancel), Duration::from_secs(60), None);
            assert_eq!(c.result.unwrap(), Finish::Cancelled);
        });
        assert!(started.elapsed() < Duration::from_secs(20));
    }

    /// One read of the error output takes at most its budget, keeping the
    /// end of what it read; the rest waits for the next.
    #[test]
    fn one_read_of_the_error_output_is_bounded() {
        let (reader, mut writer) = std::io::pipe().unwrap();
        let mut tail = Tail::from_pipe(File::from(std::os::fd::OwnedFd::from(reader))).unwrap();
        // 40 KiB, each 1 KiB block holding its own number.
        let blocks = 40;
        for n in 0..blocks {
            writer.write_all(&[n as u8; 1024]).unwrap();
        }
        let ends_with = |tail: &Tail, last: usize| tail.bytes.len() == STDERR_TAIL && tail.bytes.chunks(1024).zip(last + 1 - STDERR_TAIL / 1024..=last).all(|(b, n)| b.iter().all(|x| *x as usize == n));
        tail.drain();
        assert!(tail.pipe.is_some() && ends_with(&tail, ERR_DRAIN_BUDGET / 1024 - 1), "stopped at its budget");
        tail.drain();
        tail.drain();
        assert!(ends_with(&tail, blocks - 1), "the rest came with the next reads");
        drop(writer);
        // (A process another test is starting may hold a copy of the
        // writing end for a moment, until it execs.)
        let until = Instant::now() + Duration::from_secs(5);
        while tail.pipe.is_some() && Instant::now() < until {
            tail.drain();
            std::thread::sleep(WAKE);
        }
        assert!(tail.pipe.is_none(), "closed once it ended");
    }

    /// A companion flooding its error output, before or after its answer,
    /// still stops at a cancel or the deadline.
    #[test]
    fn a_companion_flooding_its_error_output_cannot_hold_the_caller() {
        for mode in ["err-flood", "err-flood-after"] {
            let started = Instant::now();
            let c = collect(mode, None, 4096, None, Duration::from_millis(500), None);
            assert_eq!(c.result.unwrap(), Finish::OutOfTime, "{mode}");
            assert!(started.elapsed() < Duration::from_secs(10), "{mode} held the caller");
            let cancel = AtomicBool::new(false);
            let started = Instant::now();
            std::thread::scope(|s| {
                s.spawn(|| {
                    std::thread::sleep(Duration::from_millis(300));
                    cancel.store(true, Ordering::Release);
                });
                let c = collect(mode, None, 4096, Some(&cancel), Duration::from_secs(60), None);
                assert_eq!(c.result.unwrap(), Finish::Cancelled, "{mode}");
            });
            assert!(started.elapsed() < Duration::from_secs(10), "{mode} held the caller");
        }
    }

    #[test]
    fn failures_and_cut_answers_are_errors() {
        assert!(quick("fail").result.unwrap_err().contains("failed"));
        assert!(quick("no-newline").result.unwrap_err().contains("middle"));
        assert!(quick("cut-payload").result.unwrap_err().contains("middle"));
    }

    /// A crash says why: the end of its error output, read all along so a
    /// chatty companion never blocks on a full pipe.
    #[test]
    fn a_failure_quotes_the_end_of_the_companions_error_output() {
        let message = quick("crash").result.unwrap_err();
        assert!(message.contains("failed") && message.ends_with("last words: the palette exploded ✗"), "{message}");
        assert!(message.len() < QUOTED_TAIL + 200, "only the end is quoted: {} bytes", message.len());
    }

    /// Cancelled or out of time, the companion's whole group is stopped
    /// (what it started too) and what it was writing is swept.
    #[test]
    fn everything_the_companion_started_stops_and_its_leftovers_go() {
        for cancelled in [true, false] {
            let dir = tempfile::tempdir().unwrap();
            let swept = std::sync::Mutex::new(Vec::new());
            let sweep = |pid: u32| {
                sweep_partial(dir.path(), pid);
                swept.lock().unwrap().push(pid);
            };
            let cancel = AtomicBool::new(false);
            let helper = dir.path().join("helper");
            let deadline = if cancelled { Duration::from_secs(60) } else { Duration::from_secs(3) };
            let started = Instant::now();
            let result = std::thread::scope(|s| {
                s.spawn(|| {
                    eventually("the fixture started its helper", || helper.exists());
                    if cancelled {
                        cancel.store(true, Ordering::Release);
                    }
                });
                collect("group", Some(dir.path()), 4096, Some(&cancel), deadline, Some(&sweep)).result
            });
            match cancelled {
                true => assert_eq!(result.unwrap(), Finish::Cancelled),
                false => assert_eq!(result.unwrap(), Finish::OutOfTime),
            }
            let helper: u32 = std::fs::read_to_string(&helper).unwrap().parse().unwrap();
            eventually("the companion's helper was stopped with it", || dead(helper));
            assert!(started.elapsed() < Duration::from_secs(20), "stopped, not waited for: {:?}", started.elapsed());
            let swept = swept.into_inner().unwrap();
            assert_eq!(swept.len(), 1, "swept once, after the companion was gone");
            let left: Vec<String> = std::fs::read_dir(dir.path()).unwrap().flatten().map(|e| e.file_name().to_string_lossy().into_owned()).collect();
            assert_eq!(left, ["helper"], "its half-written file is gone");
        }
    }

    /// A companion that finished leaves its files alone.
    #[test]
    fn a_finished_companion_is_not_swept() {
        let swept = AtomicBool::new(false);
        let c = collect("echo", None, 1 << 20, None, Duration::from_secs(20), Some(&|_| swept.store(true, Ordering::Relaxed)));
        assert_eq!(c.result.unwrap(), Finish::Done);
        assert!(!swept.load(Ordering::Relaxed));
        // Every other ending sweeps.
        let c = collect("fail", None, 1 << 20, None, Duration::from_secs(20), Some(&|_| swept.store(true, Ordering::Relaxed)));
        assert!(c.result.is_err() && swept.load(Ordering::Relaxed));
        swept.store(false, Ordering::Relaxed);
        let c = collect("flood", None, 4096, None, Duration::from_secs(20), Some(&|_| swept.store(true, Ordering::Relaxed)));
        assert!(c.result.is_err() && swept.load(Ordering::Relaxed));
    }

    #[test]
    fn a_missing_companion_names_where_to_install_it() {
        let message = mandara_i18n::with_language(Some(mandara_i18n::Lang::En), || missing_message(&WALLGEN));
        assert!(message.contains("mandara-wallgen") && message.contains("Studio → Wallpaper → Generator") && message.contains("mandara companion install wallgen"), "{message}");
    }

    #[test]
    fn partial_files_of_a_stopped_companion_are_swept() {
        let dir = tempfile::tempdir().unwrap();
        for name in [".a.webp.tmp-42", ".b.webm.tmp-42", ".c.webp.tmp-43", "d.tmp-42", "keep.webp", ".e.webp.tmp-42x"] {
            std::fs::write(dir.path().join(name), b"x").unwrap();
        }
        sweep_partial(dir.path(), 42);
        let mut left: Vec<String> = std::fs::read_dir(dir.path()).unwrap().flatten().map(|e| e.file_name().to_string_lossy().into_owned()).collect();
        left.sort();
        assert_eq!(left, [".c.webp.tmp-43", ".e.webp.tmp-42x", "d.tmp-42", "keep.webp"]);
    }

    /// Temporary files of processes that are gone are swept; a live
    /// process's, and names that aren't ours, stay.
    #[test]
    fn orphaned_temporary_files_of_dead_processes_are_swept() {
        let dir = tempfile::tempdir().unwrap();
        let mut child = Command::new(std::env::current_exe().unwrap()).args(args("fail", None)).stdin(Stdio::null()).stdout(Stdio::null()).spawn().unwrap();
        let dead_pid = child.id();
        child.wait().unwrap();
        assert!(gone(dead_pid) && !gone(std::process::id()));
        let me = std::process::id();
        for name in [format!(".a.webp.tmp-{dead_pid}"), format!(".a.webp.tmp-{me}"), format!(".notes.txt.tmp-{dead_pid}")] {
            std::fs::write(dir.path().join(name), b"x").unwrap();
        }
        sweep_orphaned(dir.path(), |inner| inner.ends_with(".webp"));
        let mut left: Vec<String> = std::fs::read_dir(dir.path()).unwrap().flatten().map(|e| e.file_name().to_string_lossy().into_owned()).collect();
        left.sort();
        let mut expected = vec![format!(".a.webp.tmp-{me}"), format!(".notes.txt.tmp-{dead_pid}")];
        expected.sort();
        assert_eq!(left, expected);
        assert_eq!(temporary(".a.b.tmp-7"), Some(("a.b", 7)));
        assert_eq!(temporary("a.tmp-7"), None);
        assert_eq!(temporary(".a.tmp-"), None);
        assert_eq!(temporary("..tmp-7"), None);
    }
}
