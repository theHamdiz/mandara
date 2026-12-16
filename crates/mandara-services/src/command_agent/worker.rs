//! The shell's side of the agent: a cancellable, bounded supervisor of the
//! `mandara-agent` companion. No model runtime is ever loaded here.

use super::{Event, IDLE_TIMEOUT, Request};
use crate::self_update::companions::{self, AGENT};
use anyhow::{Result, ensure};
use std::{
    io::{BufRead, Write},
    path::{Path, PathBuf},
    process::{Command, Stdio},
    sync::{
        Arc,
        atomic::{AtomicBool, Ordering},
    },
    time::{Duration, Instant},
};

/// Bound the request (both catalogs) and worker output before allocating or
/// parsing JSON, on both sides of the pipe.
pub const MAX_WIRE_BYTES: usize = 4 * 1024 * 1024;
/// Only an active worker is polled; no timer or thread exists while idle.
const CANCEL_INTERVAL: Duration = Duration::from_millis(10);
/// Small CPU models saturate memory bandwidth before a large pool helps.
const MAX_INFERENCE_THREADS: usize = 4;
/// The hidden `mandara` subcommand that prints Studio's settings catalog as
/// JSON. Run as its own short-lived process so the shell never builds (and
/// keeps) Studio's settings registry.
pub const CATALOG_SUBCOMMAND: &str = "agent-catalog";
/// The companion's subcommand that serves one request.
pub const WORKER_SUBCOMMAND: &str = "worker";
static ACTIVE: std::sync::Mutex<Vec<std::sync::Weak<AtomicBool>>> = std::sync::Mutex::new(Vec::new());
static INFERENCE: std::sync::Mutex<()> = std::sync::Mutex::new(());

struct Active(std::sync::Weak<AtomicBool>);
impl Active {
    /// Track a weak cancellation handle while its request is active or queued.
    fn new(cancel: &Arc<AtomicBool>) -> Self {
        let weak = Arc::downgrade(cancel);
        ACTIVE.lock().unwrap_or_else(|e| e.into_inner()).push(weak.clone());
        Self(weak)
    }
}
impl Drop for Active {
    fn drop(&mut self) {
        let mut active = ACTIVE.lock().unwrap_or_else(|e| e.into_inner());
        active.retain(|w| !w.ptr_eq(&self.0));
        if active.is_empty() {
            *active = Vec::new();
        }
    }
}

/// Cancel inference owned by this shell or Studio process, including queued work.
pub fn purge() {
    for cancel in ACTIVE.lock().unwrap_or_else(|e| e.into_inner()).iter().filter_map(std::sync::Weak::upgrade) {
        cancel.store(true, Ordering::Release);
    }
}

/// Count queued and running requests without retaining their model state.
pub fn active_requests() -> usize {
    ACTIVE.lock().unwrap_or_else(|e| e.into_inner()).len()
}

/// Dropping a view or replacing its query cancels its owned work.
#[derive(Default)]
pub struct Job(Arc<AtomicBool>);
impl Job {
    /// Share the cancellation flag with work owned by this view.
    pub fn cancellation(&self) -> Arc<AtomicBool> {
        self.0.clone()
    }
}
impl Drop for Job {
    fn drop(&mut self) {
        self.0.store(true, Ordering::Release);
    }
}

/// Linux procfs keeps the running inode executable after an atomic update.
fn shell_image() -> Result<PathBuf> {
    Ok(mandara_config::paths::running_image()?)
}

/// Killed and reaped on every exit path: cancellation, timeout and errors.
struct Child(std::process::Child);
impl Drop for Child {
    fn drop(&mut self) {
        let _ = self.0.kill();
        let _ = self.0.wait();
    }
}

struct Reclaim;
impl Drop for Reclaim {
    fn drop(&mut self) {
        crate::memory::request_trim();
    }
}

/// Where one supervised request runs: the companion executable, and the shell
/// image that prints the settings catalog.
struct Programs<'a> {
    companion: &'a Path,
    shell: &'a Path,
}

/// Reads `output` (made non-blocking) until EOF, polling cancellation and
/// the deadline between reads, and hands every complete line to `line`.
/// At most [`MAX_WIRE_BYTES`] are buffered. `Ok(false)`: cancelled, or
/// nobody listens any more.
fn drain(output: std::process::ChildStdout, cancel: &AtomicBool, events: &async_channel::Sender<Event>, start: Instant, deadline: Duration, mut line: impl FnMut(&[u8]) -> Result<()>) -> Result<bool> {
    let flags = rustix::fs::fcntl_getfl(&output)?;
    rustix::fs::fcntl_setfl(&output, flags | rustix::fs::OFlags::NONBLOCK)?;
    let mut output = std::io::BufReader::new(output);
    let mut pending = Vec::new();
    loop {
        if cancel.load(Ordering::Acquire) || events.is_closed() {
            return Ok(false);
        }
        ensure!(start.elapsed() < deadline, "agent idle timeout");
        match output.fill_buf() {
            Ok([]) => break,
            Ok(bytes) => {
                ensure!(pending.len() + bytes.len() <= MAX_WIRE_BYTES, "agent response too large");
                let n = bytes.len();
                pending.extend_from_slice(bytes);
                output.consume(n);
                while let Some(end) = pending.iter().position(|&b| b == b'\n') {
                    line(&pending[..end])?;
                    pending.drain(..=end);
                }
            }
            Err(error) if error.kind() == std::io::ErrorKind::WouldBlock => std::thread::sleep(CANCEL_INTERVAL),
            Err(error) => return Err(error.into()),
        }
    }
    ensure!(pending.is_empty(), "incomplete agent response");
    Ok(true)
}

/// The message shown when the companion isn't installed (translated).
pub fn missing_message() -> String {
    mandara_i18n::t("The AI agent companion isn't installed. Install it in Studio → AI Shell Agent.").to_string()
}

/// Blocking supervisor: always call on the existing background-work mechanism.
/// Starts the `mandara-agent` companion beside the shell for this request;
/// both it and the settings-catalog helper are killed and reaped on
/// cancellation, timeout and errors.
pub fn run(request: Request, cancel: Arc<AtomicBool>, events: async_channel::Sender<Event>) -> Result<()> {
    run_at(&companions::locate(&AGENT), request, cancel, events)
}

fn run_at(companion: &Path, request: Request, cancel: Arc<AtomicBool>, events: async_channel::Sender<Event>) -> Result<()> {
    if cancel.load(Ordering::Acquire) {
        return Ok(());
    }
    ensure!(companion.is_file(), "{}", missing_message());
    run_with(Programs { companion, shell: &shell_image()? }, request, cancel, events)
}

fn run_with(programs: Programs, mut request: Request, cancel: Arc<AtomicBool>, events: async_channel::Sender<Event>) -> Result<()> {
    let _reclaim = Reclaim;
    if cancel.load(Ordering::Acquire) {
        return Ok(());
    }
    let deadline = if request.prepare_index { super::INDEX_SETUP_TIMEOUT } else { IDLE_TIMEOUT };
    let start = Instant::now();
    let _active = Active::new(&cancel);
    let _permit = loop {
        if cancel.load(Ordering::Acquire) || events.is_closed() {
            return Ok(());
        }
        ensure!(start.elapsed() < deadline, "agent idle timeout");
        match INFERENCE.try_lock() {
            Ok(permit) => break permit,
            Err(std::sync::TryLockError::Poisoned(error)) => break error.into_inner(),
            Err(std::sync::TryLockError::WouldBlock) => std::thread::sleep(CANCEL_INTERVAL),
        }
    };
    let threads = std::thread::available_parallelism().map_or(1, usize::from).min(MAX_INFERENCE_THREADS).to_string();
    // Started first, so its own start-up overlaps the catalog below; it waits
    // for its request on stdin.
    let mut child = Child(
        Command::new(programs.companion)
            .arg(WORKER_SUBCOMMAND)
            .env("RAYON_NUM_THREADS", &threads)
            .env("CANDLE_NUM_THREADS", &threads)
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::null())
            .spawn()
            .map_err(|e| anyhow::anyhow!("{}: {e}", programs.companion.display()))?,
    );
    // Studio's settings catalog, printed by a short-lived copy of the shell.
    let mut catalog = Child(Command::new(programs.shell).arg(CATALOG_SUBCOMMAND).stdin(Stdio::null()).stdout(Stdio::piped()).stderr(Stdio::null()).spawn()?);
    let output = catalog.0.stdout.take().ok_or_else(|| anyhow::anyhow!("missing catalog output"))?;
    let mut settings = None;
    let finished = drain(output, &cancel, &events, start, deadline, |line| {
        ensure!(settings.is_none(), "unexpected catalog output");
        settings = Some(serde_json::from_slice::<Vec<super::catalog::Command>>(line)?);
        Ok(())
    })?;
    if !finished {
        return Ok(());
    }
    ensure!(catalog.0.wait()?.success(), "the settings catalog failed");
    drop(catalog);
    request.catalog.extend(settings.unwrap_or_default());
    let mut input = child.0.stdin.take().ok_or_else(|| anyhow::anyhow!("missing worker input"))?;
    let mut wire = Vec::new();
    super::encode(&request, &mut wire)?;
    drop(request);
    ensure!(wire.len() <= MAX_WIRE_BYTES, "agent request too large");
    // A companion that refuses the request closes its input early.
    if let Err(error) = input.write_all(&wire)
        && error.kind() != std::io::ErrorKind::BrokenPipe
    {
        return Err(error.into());
    }
    drop((input, wire));
    let output = child.0.stdout.take().ok_or_else(|| anyhow::anyhow!("missing worker output"))?;
    let finished = drain(output, &cancel, &events, start, deadline, |line| {
        let _ = events.try_send(serde_json::from_slice::<Event>(line)?);
        Ok(())
    })?;
    if !finished {
        return Ok(());
    }
    ensure!(child.0.wait()?.success(), "agent worker failed");
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    /// Verify that purge signals every owned job and frees spare tracking capacity.
    fn purge_cancels_active_requests_and_releases_tracking_storage() {
        let first = Arc::new(AtomicBool::new(false));
        let second = Arc::new(AtomicBool::new(false));
        let a = Active::new(&first);
        let b = Active::new(&second);
        assert_eq!(active_requests(), 2);
        purge();
        assert!(first.load(Ordering::Acquire));
        assert!(second.load(Ordering::Acquire));
        drop((a, b));
        assert_eq!(active_requests(), 0);
        assert_eq!(ACTIVE.lock().unwrap().capacity(), 0);
    }

    #[test]
    fn dropping_the_view_signals_cancellation_without_starting_a_runtime() {
        let job = Job::default();
        let cancel = job.cancellation();
        assert!(!cancel.load(Ordering::Acquire));
        drop(job);
        assert!(cancel.load(Ordering::Acquire));
    }
    /// A private copy of the test executable models a shell replaced by an
    /// update: its running image can still print the settings catalog.
    #[test]
    #[cfg(target_os = "linux")]
    fn replaced_executables_can_still_start_a_worker() {
        let dir = tempfile::tempdir().unwrap();
        let exe = dir.path().join("worker");
        std::fs::copy(std::env::current_exe().unwrap(), &exe).unwrap();
        std::fs::write(dir.path().join(".agent-worker-fixture"), b"owned test copy").unwrap();
        // A process another test forks while the copy is still open for
        // writing inherits that descriptor, and Linux then refuses to run the
        // copy ("Text file busy") until it execs or exits: wait it out.
        let mut tries = 0;
        let output = loop {
            match Command::new(&exe)
                .args(["--exact", "command_agent::worker::tests::deleted_executable_child", "--ignored", "--test-threads=1"])
                .env("MANDARA_AGENT_TEST_EXE", &exe)
                .output()
            {
                Err(e) if e.raw_os_error() == Some(libc::ETXTBSY) && tries < 100 => {
                    tries += 1;
                    std::thread::sleep(std::time::Duration::from_millis(20));
                }
                other => break other.unwrap(),
            }
        };
        assert!(output.status.success(), "{}", String::from_utf8_lossy(&output.stdout));
        assert!(!exe.exists());
    }

    /// Runs only inside the owned fixture created by the parent regression test.
    #[test]
    #[ignore = "subprocess fixture for replaced_executables_can_still_start_a_worker"]
    #[cfg(target_os = "linux")]
    fn deleted_executable_child() {
        let Some(expected) = std::env::var_os("MANDARA_AGENT_TEST_EXE") else {
            return;
        };
        let expected = std::path::PathBuf::from(expected);
        assert!(expected.starts_with(std::env::temp_dir()));
        assert_eq!(expected.file_name().unwrap(), "worker");
        assert_eq!(std::fs::read(expected.parent().unwrap().join(".agent-worker-fixture")).unwrap(), b"owned test copy");
        assert_eq!(std::env::current_exe().unwrap(), expected);
        std::fs::remove_file(expected).unwrap();
        let status = Command::new(shell_image().unwrap()).arg("--list").env_remove("MANDARA_AGENT_TEST_EXE").output().unwrap().status;
        assert!(status.success());
    }

    fn script(dir: &Path, name: &str, body: &str) -> PathBuf {
        use std::os::unix::fs::PermissionsExt as _;
        let path = dir.join(name);
        std::fs::write(&path, format!("#!/bin/sh\n{body}\n")).unwrap();
        std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o755)).unwrap();
        path
    }

    fn request(query: &str) -> Request {
        Request { query: query.into(), catalog: vec![super::super::catalog::Command { path: "theme mode".into(), summary: "Theme".into(), args: vec![], examples: vec![] }], engine: super::super::Engine::FunctionGemma, prepare_index: false, preferred_command: None }
    }

    /// Runs `run_with`, retrying while a fork elsewhere in the test binary
    /// briefly holds a fresh fixture open for writing ("Text file busy").
    fn supervise(programs: &Programs, query: &str) -> (Result<()>, Vec<Event>) {
        for _ in 0..100 {
            let (tx, rx) = async_channel::bounded(8);
            let result = run_with(Programs { companion: programs.companion, shell: programs.shell }, request(query), Arc::new(AtomicBool::new(false)), tx);
            if result.as_ref().is_err_and(|e| e.to_string().contains("busy")) {
                std::thread::sleep(Duration::from_millis(20));
                continue;
            }
            let mut events = Vec::new();
            while let Ok(event) = rx.try_recv() {
                events.push(event);
            }
            return (result, events);
        }
        panic!("fixtures stayed busy");
    }

    /// The supervisor hands the companion one tagged request carrying the
    /// launcher's catalog plus the settings catalog printed by the shell
    /// image, and relays its event lines.
    #[test]
    fn the_companion_gets_the_settings_catalog_and_its_events_are_relayed() {
        let dir = tempfile::tempdir().unwrap();
        let shell = script(dir.path(), "shell", &format!("[ \"$1\" = {CATALOG_SUBCOMMAND} ] || exit 9\necho '[{{\"path\":\"config set /bar/height\",\"summary\":\"Bar height\"}}]'"));
        // Echoes what it received: the protocol, then every command path.
        let companion = script(
            dir.path(),
            "companion",
            &format!(
                "[ \"$1\" = {WORKER_SUBCOMMAND} ] || exit 9\nreq=$(cat)\nproto=$(printf %s \"$req\" | grep -o '\"protocol\":[0-9]*' | tr -d '\"')\npaths=$(printf %s \"$req\" | grep -o '\"path\":\"[^\"]*\"' | tr -d '\"' | tr '\\n' ' ')\nprintf '{{\"type\":\"error\",\"message\":\"%s %s\"}}\\n' \"$proto\" \"$paths\""
            ),
        );
        let (result, events) = supervise(&Programs { companion: &companion, shell: &shell }, "dark");
        result.unwrap();
        let [Event::Error { message }] = events.as_slice() else { panic!("{events:?}") };
        assert!(message.starts_with(&format!("protocol:{}", AGENT.protocol)), "{message}");
        assert!(message.contains("path:theme mode") && message.contains("path:config set /bar/height"), "{message}");
        // A failing catalog stops the request with an error, not a hang.
        let broken = script(dir.path(), "broken-shell", "exit 1");
        let (result, events) = supervise(&Programs { companion: &companion, shell: &broken }, "dark");
        assert!(result.is_err() && events.is_empty());
    }

    #[test]
    fn a_missing_companion_is_a_clear_error_and_starts_nothing() {
        let dir = tempfile::tempdir().unwrap();
        let (tx, rx) = async_channel::bounded(2);
        let error = mandara_i18n::with_language(Some(mandara_i18n::Lang::En), || run_at(&dir.path().join("mandara-agent"), request("dark"), Arc::new(AtomicBool::new(false)), tx).unwrap_err().to_string());
        assert!(error.contains("Studio → AI Shell Agent"), "{error}");
        assert!(rx.try_recv().is_err());
        assert_eq!(active_requests(), 0);
    }

    #[test]
    fn cancelled_jobs_never_spawn_a_child() {
        let (tx, rx) = async_channel::bounded(2);
        let request = Request {
            query: "x".into(),
            catalog: vec![],
            engine: super::super::Engine::FunctionGemma,
            prepare_index: false,
            preferred_command: None,
        };
        assert!(run_at(Path::new("/nonexistent/mandara-agent"), request, Arc::new(AtomicBool::new(true)), tx).is_ok());
        assert!(rx.try_recv().is_err());
    }
}
