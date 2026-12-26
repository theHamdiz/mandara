use std::time::{Duration, Instant};

use super::*;

fn block(tags: &str) -> String {
    format!("A title w\nA appid foot\nA fullscreen 0\nA floating 0\nA selmon 1\nA tags {tags}\nA layout []=\n")
}

/// A pipe like dwl's, its reader running as in [`claim_stdin`].
struct Dwl {
    dir: tempfile::TempDir,
    pipe: Option<std::fs::File>,
    reader: Option<Reader>,
}

fn reader(feed: Feed) -> Reader {
    let (stopped, stop) = std::io::pipe().unwrap();
    Reader { stop, thread: std::thread::spawn(move || serve(feed, &stopped)) }
}

impl Dwl {
    fn start() -> Self {
        let dir = tempfile::tempdir().unwrap();
        let (read, write) = rustix::pipe::pipe().unwrap();
        let path = dir.path().join("s");
        let feed = Feed::new(read.into(), Some((listen(&path).unwrap(), path)));
        Self { dir, pipe: Some(write.into()), reader: Some(reader(feed)) }
    }

    fn write(&mut self, text: &str) {
        self.pipe.as_mut().unwrap().write_all(text.as_bytes()).unwrap();
    }

    fn connect(&self) -> Relay {
        Relay::connect_to(&self.dir.path().join("s")).unwrap()
    }
}

/// Reads until the shown tags are `want`.
fn until(relay: &mut Relay, want: u32) {
    let deadline = Instant::now() + Duration::from_secs(5);
    while relay.status.view(|_| true).outputs.get("A").map(|o| o.shown()) != Some(want) {
        assert!(Instant::now() < deadline, "never saw {want}");
        relay.read().unwrap();
        std::thread::sleep(Duration::from_millis(2));
    }
}

#[test]
fn a_shell_gets_the_state_when_it_connects_and_every_change_after() {
    let mut dwl = Dwl::start();
    dwl.write(&block("1 1 1 0"));
    let mut first = dwl.connect();
    until(&mut first, 1);
    dwl.write(&block("1 2 0 0"));
    until(&mut first, 2);
    // The shell restarts: the next one starts from the latest state.
    drop(first);
    dwl.write(&block("1 4 0 0"));
    let mut second = dwl.connect();
    until(&mut second, 4);
    // dwl quits: so does the reader, and the shells notice.
    dwl.pipe = None;
    assert!(dwl.reader.take().unwrap().thread.join().unwrap().is_none());
    assert!(!dwl.dir.path().join("s").exists(), "and its socket goes with it");
    let deadline = Instant::now() + Duration::from_secs(5);
    while second.read().is_ok() {
        assert!(Instant::now() < deadline);
        std::thread::sleep(Duration::from_millis(2));
    }
}

/// An older dwl writes to a blocking pipe: nothing a shell does may stop
/// the reading.
#[test]
fn a_shell_that_stops_reading_never_blocks_dwl() {
    let mut dwl = Dwl::start();
    let stuck = dwl.connect();
    let title = "x".repeat(3000);
    let began = Instant::now();
    for i in 0..2000 {
        let tags = format!("1 {} 0 0", 1 + i % 2);
        dwl.write(&block(&tags).replace("title w", &format!("title {title}{i}")));
    }
    assert!(began.elapsed() < Duration::from_secs(20));
    let mut fresh = dwl.connect();
    until(&mut fresh, 2);
    drop(stuck);
}

#[test]
fn only_so_many_readers_are_served() {
    let mut dwl = Dwl::start();
    dwl.write(&block("1 1 1 0"));
    let mut readers: Vec<Relay> = (0..MAX_READERS).map(|_| dwl.connect()).collect();
    readers.iter_mut().for_each(|r| until(r, 1));
    let mut extra = dwl.connect();
    let deadline = Instant::now() + Duration::from_secs(5);
    while extra.read().is_ok() {
        assert!(Instant::now() < deadline, "one too many was kept");
        std::thread::sleep(Duration::from_millis(2));
    }
    // One leaves, and there is room again.
    readers.pop();
    std::thread::sleep(Duration::from_millis(50));
    until(&mut dwl.connect(), 1);
}

#[test]
fn the_socket_is_for_this_user_only() {
    use std::os::unix::fs::PermissionsExt as _;
    let dwl = Dwl::start();
    let mode = std::fs::metadata(dwl.dir.path().join("s")).unwrap().permissions().mode();
    assert_eq!(mode & 0o777, 0o600);
}

/// A terminal, a file or a pipe from anything but the display's server is
/// not dwl's.
#[test]
fn another_standard_input_is_left_alone() {
    let file = std::fs::File::open("/dev/null").unwrap();
    assert_eq!(pipe_inode(file.as_raw_fd()), None);
    let (read, _write) = rustix::pipe::pipe().unwrap();
    assert!(pipe_inode(read.as_raw_fd()).unwrap() > 0);
}

/// What a dwl shortcut starts has dwl's own standard input: a pipe, perhaps,
/// but one dwl reads.
#[cfg(target_os = "linux")]
#[test]
fn only_the_writing_end_makes_a_pipe_dwls() {
    let (read, write) = rustix::pipe::pipe().unwrap();
    let inode = pipe_inode(read.as_raw_fd()).unwrap();
    let me = std::process::id();
    assert_eq!(writes_pipe(me, inode), Some(true));
    assert_eq!(writes_pipe(me, inode.wrapping_add(1)), Some(false));
    drop(write);
    assert_eq!(writes_pipe(me, inode), Some(false));
}

#[cfg(target_os = "linux")]
#[test]
fn only_a_dwl_may_keep_its_descriptors_to_itself() {
    use crate::model::CompositorKind::{Dwl, MangoWM};
    assert_eq!(whose(Some(Dwl), Some(true)), Input::Dwl);
    assert_eq!(whose(None, Some(true)), Input::Dwl, "a renamed dwl");
    assert_eq!(whose(Some(Dwl), None), Input::Likely);
    assert_eq!(whose(None, None), Input::Other);
    for writes in [Some(true), None] {
        assert_eq!(whose(Some(MangoWM), writes), Input::Other);
    }
    assert_eq!(whose(Some(Dwl), Some(false)), Input::Other);
}

#[test]
fn a_socket_still_served_is_never_replaced() {
    let mut dwl = Dwl::start();
    dwl.write(&block("1 1 1 0"));
    let path = dwl.dir.path().join("s");
    assert!(answers(&path) && listen(&path).is_err());
    until(&mut dwl.connect(), 1);
    // Its reader has gone without a word: the socket is only a file now.
    drop(UnixListener::bind(dwl.dir.path().join("old")).unwrap());
    let old = dwl.dir.path().join("old");
    assert!(old.exists() && !answers(&old));
    listen(&old).unwrap();
    assert!(!answers(&dwl.dir.path().join("never")));
}

/// A restart without the supervisor: the next process continues from what
/// dwl said last, mid-line and mid-block, and nothing written meanwhile is
/// lost.
#[test]
fn a_restart_hands_everything_over() {
    let mut dwl = Dwl::start();
    dwl.write(&block("1 1 1 0"));
    dwl.write("A title next\nA appid two\nA tags 3 2 2 0\nA lay");
    let mut shell = dwl.connect();
    until(&mut shell, 1);
    let Reader { mut stop, thread } = dwl.reader.take().unwrap();
    // Everything written is read first here; what isn't stays in the pipe.
    std::thread::sleep(Duration::from_millis(50));
    stop.write_all(&[1]).unwrap();
    let left = thread.join().unwrap().expect("dwl is still there");
    dwl.write("out [M]\nA title last\n");

    let mut state = Vec::new();
    left.write_down().unwrap().read_to_end(&mut state).unwrap();
    let Feed { pipe, shared, .. } = left;
    drop(shared);
    let path = dwl.dir.path().join("s");
    let mut feed = Feed::new(pipe, Some((listen(&path).unwrap(), path)));
    feed.restore(&state);
    assert_eq!(feed.status.view(|_| true).outputs["A"].shown(), 1, "known before dwl says anything");
    dwl.reader = Some(reader(feed));
    let mut shell = dwl.connect();
    until(&mut shell, 2);
    let a = &shell.status.view(|_| true).outputs["A"];
    assert_eq!((a.title.as_str(), a.app_id.as_str(), a.symbol.as_str()), ("next", "two", "[M]"));
}

/// Without a descriptor left for it, a new reader stays in line. Runs in a
/// process of its own, whose limit it lowers.
#[test]
fn a_reader_that_cannot_be_taken_in_costs_nothing() {
    const ALONE: &str = "MANDARA_TEST_ALONE";
    if std::env::var_os(ALONE).is_none() {
        let name = "dwl::relay::tests::a_reader_that_cannot_be_taken_in_costs_nothing";
        let run = std::process::Command::new(std::env::current_exe().unwrap()).args([name, "--exact"]).env(ALONE, "1").output().unwrap();
        let said = String::from_utf8_lossy(&run.stdout);
        assert!(run.status.success() && said.contains("1 passed"), "{said}{}", String::from_utf8_lossy(&run.stderr));
        return;
    }
    let mut dwl = Dwl::start();
    dwl.write(&block("1 1 1 0"));
    until(&mut dwl.connect(), 1);
    std::thread::sleep(Duration::from_millis(50));
    // One descriptor is free: the connection's own end takes it.
    let next = std::fs::File::open("/dev/null").unwrap();
    let mut limit = libc::rlimit { rlim_cur: 0, rlim_max: 0 };
    // SAFETY: both calls get a live struct.
    let set = |cur: libc::rlim_t, limit: &mut libc::rlimit| unsafe {
        assert_eq!(libc::getrlimit(libc::RLIMIT_NOFILE, limit), 0);
        let before = std::mem::replace(&mut limit.rlim_cur, cur);
        assert_eq!(libc::setrlimit(libc::RLIMIT_NOFILE, limit), 0);
        before
    };
    let before = set(next.as_raw_fd() as libc::rlim_t + 1, &mut limit);
    drop(next);
    let mut waiting = dwl.connect();
    let spent = || {
        let mut now = libc::timespec { tv_sec: 0, tv_nsec: 0 };
        // SAFETY: a live struct to fill.
        assert_eq!(unsafe { libc::clock_gettime(libc::CLOCK_PROCESS_CPUTIME_ID, &mut now) }, 0);
        Duration::new(now.tv_sec as u64, now.tv_nsec as u32)
    };
    let began = spent();
    std::thread::sleep(Duration::from_millis(500));
    let busy = spent() - began;
    assert!(busy < Duration::from_millis(100), "{busy:?} of work in half a second of waiting");
    set(before, &mut limit);
    until(&mut waiting, 1);
}
