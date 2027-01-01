//! Shared ext/wlr clipboard watching, with bounded reads and explicit shutdown.

use super::*;
use wl_clipboard_rs::watch::{CancelHandle, ClipboardEvent, ClipboardType, Watcher};

pub(super) enum Event {
    Ready(bool),
    /// A client took ownership of the selection (emitted before reading the
    /// offer, even if it turns out to be excluded, secret, or oversized).
    Claimed,
    Entry(ClipEntry),
    /// The selection became empty at the recorded `Shared::selection_gen`.
    Cleared(u64),
}

/// Delays between watcher restarts (growing), and how long a run counts as stable.
const RESTART_MIN: Duration = Duration::from_secs(1);
const RESTART_MAX: Duration = Duration::from_secs(30);
const RESTART_STABLE: Duration = Duration::from_secs(60);
/// How often the backoff sleep checks for stop so Drop stays responsive.
const RESTART_POLL: Duration = Duration::from_millis(250);

#[derive(Default)]
struct StopState {
    stopped: bool,
    handle: Option<CancelHandle>,
}

/// Dropping the service wakes its watcher even when the clipboard is idle.
/// Call [`Stop::finish_blocking`] on shutdown when disk cleanup needs to be
/// sure the watcher thread is no longer writing to the clipboard store.
pub(super) struct Stop {
    state: Arc<Mutex<StopState>>,
    thread: Option<std::thread::JoinHandle<()>>,
}

impl Stop {
    fn signal(&mut self) {
        let mut state = self.state.lock().unwrap_or_else(|e| e.into_inner());
        state.stopped = true;
        if let Some(handle) = state.handle.take() {
            handle.cancel();
        }
    }

    pub(super) fn finish_blocking(mut self) {
        self.signal();
        if let Some(thread) = self.thread.take() {
            let _ = thread.join();
        }
    }
}

impl Drop for Stop {
    fn drop(&mut self) {
        self.signal();
    }
}

pub(super) fn start(events: async_channel::Sender<Event>, shared: Arc<Mutex<Shared>>) -> Stop {
    let state = Arc::new(Mutex::new(StopState::default()));
    let control = state.clone();
    let failed = events.clone();
    let thread = match std::thread::Builder::new().name("mandara-clipboard-watch".into()).spawn(move || {
        let mut backoff = crate::runtime::Backoff::new(RESTART_MIN, RESTART_MAX);
        loop {
            let started = std::time::Instant::now();
            let outcome = run(&events, shared.clone(), control.clone());
            let stopped = control.lock().unwrap_or_else(|e| e.into_inner()).stopped;
            if stopped || events.is_closed() {
                return;
            }
            // The compositor went away or the seat ended: say so, then try
            // again instead of leaving the history dead until restart.
            let _ = events.send_blocking(Event::Ready(false));
            match outcome {
                Err(e) => tracing::warn!("clipboard watcher: {e}"),
                Ok(()) => tracing::info!("clipboard watcher: the event stream ended"),
            }
            if started.elapsed() > RESTART_STABLE {
                backoff.reset();
            }
            let until = std::time::Instant::now() + backoff.next_delay();
            while std::time::Instant::now() < until {
                if control.lock().unwrap_or_else(|e| e.into_inner()).stopped || events.is_closed() {
                    return;
                }
                std::thread::sleep(RESTART_POLL);
            }
        }
    }) {
        Ok(thread) => Some(thread),
        Err(e) => {
            let _ = failed.try_send(Event::Ready(false));
            tracing::warn!("starting clipboard watcher: {e}");
            None
        }
    };
    Stop { state, thread }
}

fn run(events: &async_channel::Sender<Event>, shared: Arc<Mutex<Shared>>, control: Arc<Mutex<StopState>>) -> Result<(), String> {
    let mut watcher = Watcher::new(ClipboardType::Regular, wl_clipboard_rs::paste::Seat::Unspecified).map_err(|e| e.to_string())?;
    {
        let mut state = control.lock().unwrap_or_else(|e| e.into_inner());
        if state.stopped { return Ok(()); }
        state.handle = Some(watcher.cancel_handle());
    }
    if events.send_blocking(Event::Ready(true)).is_err() { return Ok(()); }
    while !events.is_closed() {
        let Some(event) = watcher.next_event().map_err(|e| e.to_string())? else { break };
        match event {
            ClipboardEvent::Changed { mime_types, mut offer, .. } => {
                let types: Vec<&str> = mime_types.iter().map(String::as_str).collect();
                let (policy, app) = shared
                    .lock()
                    .map(|mut s| {
                        s.selection_gen = s.selection_gen.wrapping_add(1);
                        (s.policy.clone(), s.focused_app.clone())
                    })
                    .unwrap_or_default();
                if events.send_blocking(Event::Claimed).is_err() {
                    break;
                }
                let mut pin = BlobPin::new(shared.clone());
                let offer = std::cell::RefCell::new(&mut offer);
                let entry = capture_with_pin(
                    &store_dir(),
                    &types,
                    &policy,
                    &app,
                    Some(&mut pin),
                    |mime| read(offer.borrow_mut().receive(mime).ok()?, READ_TIMEOUT, read_limit_for_mime(mime, &policy)),
                    |mime| match serve::own(&types, |mark| read(offer.borrow_mut().receive(mark).ok()?, READ_TIMEOUT, MARK_LIMIT)) {
                        Some(blob) => Some(blob),
                        None => read_blob(offer.borrow_mut().receive(mime).ok()?, READ_TIMEOUT, read_limit_for_mime(mime, &policy)).map(Arc::new),
                    },
                );
                if let Some(entry) = entry {
                    let has_blob = matches!(entry.content, crate::clipboard::ClipContent::Image { .. } | crate::clipboard::ClipContent::TextFile { .. });
                    if events.send_blocking(Event::Entry(entry)).is_err() {
                        break;
                    }
                    if has_blob {
                        pin.release_into_queue();
                    }
                }
            }
            ClipboardEvent::Cleared { .. } => {
                let generation = shared
                    .lock()
                    .map(|mut s| {
                        s.selection_gen = s.selection_gen.wrapping_add(1);
                        s.selection_gen
                    })
                    .unwrap_or(0);
                if events.send_blocking(Event::Cleared(generation)).is_err() {
                    break;
                }
            }
        }
    }
    Ok(())
}

/// Longest answer read from an offer that says it is this shell's.
const MARK_LIMIT: usize = 256;

/// Bounds pipe reads by the offered MIME type instead of always reading up to `READ_CEILING`.
fn read_limit_for_mime(mime: &str, policy: &ClipboardPolicy) -> usize {
    if mime.starts_with("image/") {
        READ_CEILING.min(policy.max_image)
    } else if mime == URI_LIST || mime == GNOME_FILES {
        files_read_limit(policy)
    } else {
        READ_CEILING.min(policy.max_text)
    }
}

/// A clipboard owner may never close its pipe. Bound both time and memory;
/// one byte beyond the limit lets the existing capture policy reject it.
pub(super) fn read(source: impl Read + AsFd, timeout: Duration, limit: usize) -> Option<Vec<u8>> {
    let mut bytes = Vec::new();
    drain(source, timeout, limit, |chunk| {
        bytes.extend_from_slice(chunk);
        Some(())
    })?;
    Some(bytes)
}

/// [`read`] straight into a file, for pictures.
fn read_blob(source: impl Read + AsFd, timeout: Duration, limit: usize) -> Option<blob::Blob> {
    let mut file = blob::Writer::new().map_err(|e| tracing::warn!("clipboard: {e}")).ok()?;
    drain(source, timeout, limit, |chunk| file.write_all(chunk).ok())?;
    file.finish().ok()
}

/// Hands `take` what `source` sends until it ends or `limit` is passed by
/// one byte; `None` when it doesn't end in time.
fn drain(mut source: impl Read + AsFd, timeout: Duration, limit: usize, mut take: impl FnMut(&[u8]) -> Option<()>) -> Option<()> {
    use rustix::event::{PollFd, PollFlags, Timespec, poll};
    let deadline = std::time::Instant::now() + timeout;
    let mut taken = 0;
    let mut chunk = vec![0u8; READ_CHUNK.min(limit.saturating_add(1))];
    loop {
        let remaining = deadline.saturating_duration_since(std::time::Instant::now());
        if remaining.is_zero() { return None; }
        let timeout = Timespec { tv_sec: remaining.as_secs() as i64, tv_nsec: i64::from(remaining.subsec_nanos()) };
        let mut fds = [PollFd::new(&source, PollFlags::IN)];
        match poll(&mut fds, Some(&timeout)) {
            Ok(0) => return None,
            Ok(_) => {}
            Err(rustix::io::Errno::INTR) => continue,
            Err(_) => return None,
        }
        let wanted = chunk.len().min(limit.saturating_add(1).saturating_sub(taken));
        match source.read(&mut chunk[..wanted]) {
            Ok(0) => return Some(()),
            Ok(n) => {
                take(&chunk[..n])?;
                taken += n;
                if taken > limit { return Some(()); }
            }
            Err(e) if e.kind() == std::io::ErrorKind::Interrupted => {}
            Err(_) => return None,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Keep stalled-source tests quick without changing the production bound.
    const TEST_WAIT: Duration = Duration::from_millis(20);
    /// Time for the isolated compositor to transfer a fixture selection.
    const FIXTURE_WAIT: Duration = Duration::from_secs(5);

    #[test]
    fn reads_are_bounded_per_mime_type() {
        let policy = ClipboardPolicy { max_text: 4096, max_image: 2 * MIB, ..Default::default() };
        assert_eq!(read_limit_for_mime("text/plain", &policy), 4096);
        assert_eq!(read_limit_for_mime("image/png", &policy), 2 * MIB);
        assert_eq!(read_limit_for_mime(URI_LIST, &policy), MIB);
    }

    #[test]
    fn reads_finish_at_eof_and_keep_only_one_byte_past_the_limit() {
        let (rd, mut wr) = std::io::pipe().unwrap();
        wr.write_all(b"hello").unwrap();
        drop(wr);
        assert_eq!(read(rd, TEST_WAIT, 8), Some(b"hello".to_vec()));
        let (rd, mut wr) = std::io::pipe().unwrap();
        wr.write_all(&[0; 128]).unwrap();
        assert_eq!(read(rd, TEST_WAIT, 16).unwrap().len(), 17);
    }

    #[test]
    fn a_source_that_never_closes_does_not_stall_the_watcher() {
        let (rd, mut wr) = std::io::pipe().unwrap();
        wr.write_all(b"partial").unwrap();
        assert_eq!(read(rd, TEST_WAIT, 128), None);
    }

    #[test]
    #[ignore = "requires the isolated KWin container and its marker"]
    fn native_kwin_clipboard_capture_and_idle_shutdown() {
        let runtime = PathBuf::from(std::env::var_os("XDG_RUNTIME_DIR").unwrap());
        assert!(runtime.starts_with("/tmp") || runtime.starts_with("/var/tmp"));
        assert_eq!(std::fs::read_to_string(runtime.join(".mandara-kwin-test")).unwrap().trim(), "mandara isolated kwin test");
        assert_eq!(std::env::var("DBUS_SYSTEM_BUS_ADDRESS").unwrap(), "unix:path=/nonexistent");
        let (tx, rx) = async_channel::bounded(EVENT_QUEUE);
        let stop = start(tx, Arc::default());
        let receive = || crate::runtime::block_on(async {
            use futures::FutureExt as _;
            futures::select! {
                event = rx.recv().fuse() => event.ok(),
                _ = futures::FutureExt::fuse(async_io::Timer::after(FIXTURE_WAIT)) => panic!("clipboard fixture timed out"),
            }
        });
        assert!(matches!(receive(), Some(Event::Ready(true))));
        serve(b"Mandara isolated clipboard fixture".to_vec(), None).unwrap();
        loop {
            if let Some(Event::Entry(entry)) = receive() {
                assert_eq!(entry.preview(128), "Mandara isolated clipboard fixture");
                break;
            }
        }
        drop(stop);
        while receive().is_some() {}
    }
}
