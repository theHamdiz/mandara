use std::time::{Duration, Instant};

use super::*;

fn block(tags: &str) -> String {
    format!("A title w\nA appid foot\nA fullscreen 0\nA floating 0\nA selmon 1\nA tags {tags}\nA layout []=\n")
}

/// A pipe like dwl's, its reader running as in [`claim_stdin`].
struct Dwl {
    dir: tempfile::TempDir,
    pipe: Option<std::fs::File>,
    reader: Option<std::thread::JoinHandle<()>>,
}

impl Dwl {
    fn start() -> Self {
        let dir = tempfile::tempdir().unwrap();
        let (read, write) = rustix::pipe::pipe().unwrap();
        let listener = listen(&dir.path().join("s")).unwrap();
        let reader = std::thread::spawn(move || serve(read.into(), Some(listener)));
        Self { dir, pipe: Some(write.into()), reader: Some(reader) }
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
    dwl.reader.take().unwrap().join().unwrap();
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
    let inode = pipe_inode(read.as_raw_fd()).unwrap();
    #[cfg(target_os = "linux")]
    {
        assert!(holds_pipe(std::process::id(), inode));
        assert!(!holds_pipe(std::process::id(), inode.wrapping_add(1)));
        assert!(!holds_pipe(1, inode), "another process doesn't hold it");
    }
    assert!(inode > 0);
}
