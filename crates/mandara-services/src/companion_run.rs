//! Runs a first-party companion ([`mandara_version::companions`]) for one
//! request: the shell writes a JSON request on its input and closes it, and
//! the companion answers with newline-delimited JSON events on its output,
//! some of them followed by a raw payload of a size the event names (a
//! picture's pixels, so nothing is encoded twice). The companion is killed
//! and reaped on every exit path (cancellation, the deadline, a malformed
//! answer, an error in the caller's handler), and its output is bounded
//! before anything is allocated for it.
//!
//! The wallpaper generator (`mandara-wallgen`) and Boot look
//! (`mandara-boot-look`) run through this; nothing of their rendering or
//! boot code is linked into the shell.

use std::io::{BufRead as _, Write as _};
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::{Duration, Instant};

use mandara_i18n::{tf, tr};
use mandara_version::companions::Companion;

/// How often cancellation and the deadline are checked while the companion
/// is quiet (its output wakes the reader at once).
const WAKE: Duration = Duration::from_millis(10);
/// Read size from the companion's output.
const CHUNK: usize = 64 << 10;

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
    /// The companion answered and exited successfully.
    Done,
    /// Cancelled: the companion (`pid`) was killed and reaped. Files it was
    /// writing carry its pid in their temporary names.
    Cancelled { pid: u32 },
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

/// Killed and reaped however the run ends.
struct Child(std::process::Child);

impl Drop for Child {
    fn drop(&mut self) {
        let _ = self.0.kill();
        let _ = self.0.wait();
    }
}

/// Starts the companion, hands it the request and passes every message to
/// `on`. `on` returns `Some(n)` after a line that announces an `n`-byte
/// payload. Blocking: call on a background thread.
pub fn run(r: Run<'_>, mut on: impl FnMut(Message<'_>) -> Result<Option<usize>, String>) -> Result<Finish, String> {
    let cancelled = || r.cancel.is_some_and(|c| c.load(Ordering::Acquire));
    let start = Instant::now();
    let mut child = Child(
        Command::new(r.program)
            .args(r.args)
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::null())
            .spawn()
            .map_err(|e| format!("{}: {e}", r.program.display()))?,
    );
    let pid = child.0.id();
    if let Some(mut input) = child.0.stdin.take() {
        // A companion that refuses the request closes its input early.
        if let Err(e) = input.write_all(r.request)
            && e.kind() != std::io::ErrorKind::BrokenPipe
        {
            return Err(e.to_string());
        }
    }
    let output = child.0.stdout.take().ok_or("missing companion output")?;
    let flags = rustix::fs::fcntl_getfl(&output).map_err(|e| e.to_string())?;
    rustix::fs::fcntl_setfl(&output, flags | rustix::fs::OFlags::NONBLOCK).map_err(|e| e.to_string())?;
    let mut output = std::io::BufReader::with_capacity(CHUNK, output);
    let mut line = Vec::new();
    let mut payload: Option<(Vec<u8>, usize)> = None;
    let mut total = 0usize;
    loop {
        if cancelled() {
            drop(child);
            return Ok(Finish::Cancelled { pid });
        }
        if start.elapsed() >= r.deadline {
            return Err(tf("{binary} took too long and was stopped", &[("binary", &r.companion.binary)]));
        }
        let bytes = match output.fill_buf() {
            Ok([]) => break,
            Ok(bytes) => bytes,
            Err(e) if e.kind() == std::io::ErrorKind::WouldBlock => {
                wait_readable(output.get_ref());
                continue;
            }
            Err(e) if e.kind() == std::io::ErrorKind::Interrupted => continue,
            Err(e) => return Err(e.to_string()),
        };
        let n = bytes.len();
        total += n;
        if total > r.max_output {
            return Err(tf("{binary} answered with more than expected", &[("binary", &r.companion.binary)]));
        }
        let mut used = 0;
        while used < n {
            let rest = &bytes[used..];
            if let Some((buf, want)) = payload.as_mut() {
                let take = (*want - buf.len()).min(rest.len());
                buf.extend_from_slice(&rest[..take]);
                used += take;
                if buf.len() == *want {
                    let (buf, _) = payload.take().unwrap_or_default();
                    on(Message::Payload(buf))?;
                }
                continue;
            }
            match rest.iter().position(|&b| b == b'\n') {
                Some(end) => {
                    line.extend_from_slice(&rest[..end]);
                    used += end + 1;
                    if let Some(size) = on(Message::Line(&line))? {
                        if size > r.max_output.saturating_sub(total.saturating_sub(n - used)) {
                            return Err(tf("{binary} answered with more than expected", &[("binary", &r.companion.binary)]));
                        }
                        if size == 0 {
                            on(Message::Payload(Vec::new()))?;
                        } else {
                            // Reserved once, filled straight from the pipe.
                            payload = Some((Vec::with_capacity(size), size));
                        }
                    }
                    line.clear();
                }
                None => {
                    line.extend_from_slice(rest);
                    used = n;
                }
            }
        }
        output.consume(n);
    }
    if !line.is_empty() || payload.is_some() {
        return Err(tf("{binary} stopped in the middle of its answer", &[("binary", &r.companion.binary)]));
    }
    let status = child.0.wait().map_err(|e| e.to_string())?;
    if cancelled() {
        return Ok(Finish::Cancelled { pid });
    }
    if !status.success() {
        return Err(tf("{binary} failed ({status})", &[("binary", &r.companion.binary), ("status", &status)]));
    }
    Ok(Finish::Done)
}

/// Waits until the companion's output has something (or [`WAKE`] passes).
fn wait_readable(fd: &impl std::os::fd::AsFd) {
    use rustix::event::{PollFd, PollFlags, Timespec, poll};
    let mut fds = [PollFd::new(fd, PollFlags::IN | PollFlags::HUP | PollFlags::ERR)];
    let timeout = Timespec { tv_sec: 0, tv_nsec: WAKE.as_nanos() as i64 };
    if poll(&mut fds, Some(&timeout)).is_err() {
        std::thread::sleep(WAKE);
    }
}

/// Removes what a cancelled companion (`pid`) left half-written in `dir`:
/// hidden temporary files named `.<name>.tmp-<pid>`.
pub fn sweep_partial(dir: &Path, pid: u32) {
    let suffix = format!(".tmp-{pid}");
    for entry in std::fs::read_dir(dir).into_iter().flatten().flatten() {
        let name = entry.file_name();
        let name = name.to_string_lossy();
        if name.starts_with('.') && name.ends_with(&suffix) && entry.file_type().is_ok_and(|t| t.is_file()) {
            let _ = std::fs::remove_file(entry.path());
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use mandara_version::companions::WALLGEN;

    fn script(dir: &Path, body: &str) -> PathBuf {
        use std::os::unix::fs::PermissionsExt as _;
        let path = dir.join("companion");
        std::fs::write(&path, format!("#!/bin/sh\n{body}\n")).unwrap();
        std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o755)).unwrap();
        path
    }

    /// Runs `program`, retrying while a fork elsewhere in the test binary
    /// briefly holds the fresh script open for writing ("Text file busy").
    fn run_collect(program: &Path, max: usize, cancel: Option<&AtomicBool>, deadline: Duration) -> (Result<Finish, String>, Vec<String>, Vec<Vec<u8>>) {
        for _ in 0..100 {
            let (mut lines, mut payloads) = (Vec::new(), Vec::new());
            let result = run(Run { companion: &WALLGEN, program, args: &["serve"], request: b"{\"op\":\"x\"}", deadline, max_output: max, cancel }, |m| match m {
                Message::Line(l) => {
                    let l = String::from_utf8_lossy(l).into_owned();
                    let size = l.strip_prefix("payload ").and_then(|n| n.parse().ok());
                    lines.push(l);
                    Ok(size)
                }
                Message::Payload(p) => {
                    payloads.push(p);
                    Ok(None)
                }
            });
            if result.as_ref().is_err_and(|e| e.contains("busy")) {
                std::thread::sleep(Duration::from_millis(20));
                continue;
            }
            return (result, lines, payloads);
        }
        panic!("the fixture stayed busy");
    }

    #[test]
    fn lines_and_payloads_arrive_in_order_and_the_request_is_delivered() {
        let dir = tempfile::tempdir().unwrap();
        // Echoes the request, then a 5-byte payload split over two writes.
        let p = script(dir.path(), "[ \"$1\" = serve ] || exit 9\nreq=$(cat)\necho \"got $req\"\necho 'payload 5'\nprintf 'ab'\nsleep 0.05\nprintf 'cde'\necho done");
        let (result, lines, payloads) = run_collect(&p, 1 << 20, None, Duration::from_secs(10));
        assert_eq!(result.unwrap(), Finish::Done);
        assert_eq!(lines, ["got {\"op\":\"x\"}", "payload 5", "done"]);
        assert_eq!(payloads, [b"abcde".to_vec()]);
    }

    #[test]
    fn output_beyond_the_bound_is_refused_and_the_companion_stopped() {
        let dir = tempfile::tempdir().unwrap();
        let p = script(dir.path(), "cat >/dev/null\nwhile :; do echo xxxxxxxxxxxxxxxxxxxxxxxxxxxxxxx; done");
        let (result, ..) = run_collect(&p, 4096, None, Duration::from_secs(10));
        assert!(result.unwrap_err().contains("more than expected"));
        // A payload announced larger than what is left is refused before
        // anything is allocated for it.
        let p = script(dir.path(), "cat >/dev/null\necho 'payload 999999'");
        let (result, _, payloads) = run_collect(&p, 4096, None, Duration::from_secs(10));
        assert!(result.unwrap_err().contains("more than expected") && payloads.is_empty());
    }

    #[test]
    fn cancellation_and_the_deadline_kill_a_quiet_companion() {
        let dir = tempfile::tempdir().unwrap();
        let p = script(dir.path(), "cat >/dev/null\nsleep 30");
        let cancel = AtomicBool::new(false);
        let started = Instant::now();
        std::thread::scope(|s| {
            s.spawn(|| {
                std::thread::sleep(Duration::from_millis(100));
                cancel.store(true, Ordering::Release);
            });
            let (result, ..) = run_collect(&p, 4096, Some(&cancel), Duration::from_secs(60));
            assert!(matches!(result.unwrap(), Finish::Cancelled { pid } if pid > 0));
        });
        assert!(started.elapsed() < Duration::from_secs(10), "killed, not waited for");
        let (result, ..) = run_collect(&p, 4096, None, Duration::from_millis(200));
        assert!(result.unwrap_err().contains("too long"));
    }

    #[test]
    fn failures_and_cut_answers_are_errors() {
        let dir = tempfile::tempdir().unwrap();
        let p = script(dir.path(), "cat >/dev/null\nexit 3");
        assert!(run_collect(&p, 4096, None, Duration::from_secs(10)).0.unwrap_err().contains("failed"));
        let p = script(dir.path(), "cat >/dev/null\nprintf 'no newline'");
        assert!(run_collect(&p, 4096, None, Duration::from_secs(10)).0.unwrap_err().contains("middle"));
        let p = script(dir.path(), "cat >/dev/null\necho 'payload 10'\nprintf 'abc'");
        assert!(run_collect(&p, 4096, None, Duration::from_secs(10)).0.unwrap_err().contains("middle"));
    }

    #[test]
    fn a_missing_companion_names_where_to_install_it() {
        let message = mandara_i18n::with_language(Some(mandara_i18n::Lang::En), || missing_message(&WALLGEN));
        assert!(message.contains("mandara-wallgen") && message.contains("Studio → Wallpaper → Generator") && message.contains("mandara companion install wallgen"), "{message}");
    }

    #[test]
    fn partial_files_of_a_cancelled_companion_are_swept() {
        let dir = tempfile::tempdir().unwrap();
        for name in [".a.webp.tmp-42", ".b.webm.tmp-42", ".c.webp.tmp-43", "d.tmp-42", "keep.webp"] {
            std::fs::write(dir.path().join(name), b"x").unwrap();
        }
        sweep_partial(dir.path(), 42);
        let mut left: Vec<String> = std::fs::read_dir(dir.path()).unwrap().flatten().map(|e| e.file_name().to_string_lossy().into_owned()).collect();
        left.sort();
        assert_eq!(left, [".c.webp.tmp-43", "d.tmp-42", "keep.webp"]);
    }
}
