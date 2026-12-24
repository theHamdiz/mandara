//! Large pictures and videos are decoded in a process of their own.
//!
//! A phone's 48 megapixels take 150 MB and more to decode, whatever is left
//! of them after: more than the whole shell. So this program starts itself
//! once more for one picture. That process has a limit on its memory and on
//! its time, ends with the shell or as soon as nobody wants the picture any
//! more (and what it started with it), and answers with the picture at the size
//! a puzzle keeps, which is read like any stranger's: a known beginning, a
//! size within bounds and exactly the pixels for it.

use std::io::{self, Read, Write};
use std::os::fd::AsFd as _;
use std::os::unix::process::CommandExt as _;
use std::path::Path;
use std::process::{Child, ChildStdout, Command, Stdio};
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::{Duration, Instant};

use image::RgbImage;
use mandara_services::renderer_worker::parent_death_signal;

use super::picture::{self, KEEP_PX};
use crate::wallpaper::{FIT_MAX_DECODE_BYTES, Room, Unfit};

/// The hidden subcommand of `mandara` that ends in [`main`].
pub const COMMAND: &str = "picture-worker";
/// What decoding may take there: 48 megapixels of a JPEG that comes in
/// passes, which is worked out in three times the room of its pixels.
const ROOM: Room = Room { file: 64 << 20, all: 3 * FIT_MAX_DECODE_BYTES + (64 << 20), guarded: true };
/// The process' own limit: that and what it is itself.
const MEMORY: u64 = ROOM.all + ITSELF;
const ITSELF: u64 = 96 << 20;
/// A video is decoded by ffmpeg mostly, which takes on the limit.
const VIDEO_MEMORY: u64 = 4 << 30;
/// Decoding takes a second or two; a disk may have to wake up first.
const TIME: Duration = Duration::from_secs(30);
/// How often it is asked whether the picture is still wanted.
const LOOK: Duration = Duration::from_millis(100);
/// How an answer starts, so nothing else is taken for one.
const HELLO: [u8; 8] = *b"mdr-pic1";
const PICTURE: u8 = b'p';
const TOO_LARGE: u8 = b'l';
const UNUSABLE: u8 = b'u';
/// Bytes of a reason, which only the log shows.
const MAX_REASON: u32 = 512;

/// The process' own part: decodes `path` and answers on standard output.
pub fn main(path: &Path) -> io::Result<()> {
    let picture = if mandara_media::is_video(path) { picture::first_frame(path) } else { picture::decode(path, room()) };
    answer(&picture, &mut io::stdout().lock())
}

/// [`ROOM`], or less where the system leaves less: a picture past it is
/// told to be too large before it runs out.
fn room() -> Room {
    let all = hard_limit(MEMORY_LIMIT).map_or(ROOM.all, |most| most.saturating_sub(ITSELF).min(ROOM.all));
    Room { all, ..ROOM }
}

/// The beginning, what follows, two numbers and that many bytes: a picture's
/// sides and pixels, or a reason's length and text.
fn answer(result: &Result<RgbImage, Unfit>, out: &mut impl Write) -> io::Result<()> {
    let (kind, (a, b), bytes) = match result {
        Ok(picture) => (PICTURE, picture.dimensions(), picture.as_raw().as_slice()),
        Err(why) => {
            let (kind, text) = match why {
                Unfit::TooLarge(text) => (TOO_LARGE, text),
                Unfit::Unusable(text) => (UNUSABLE, text),
            };
            let bytes = &text.as_bytes()[..text.len().min(MAX_REASON as usize)];
            (kind, (bytes.len() as u32, 0), bytes)
        }
    };
    out.write_all(&HELLO)?;
    out.write_all(&[kind])?;
    out.write_all(&a.to_le_bytes())?;
    out.write_all(&b.to_le_bytes())?;
    out.write_all(bytes)?;
    out.flush()
}

/// Reads an [`answer`]. Nothing is set aside for a picture before its size
/// is known to be one a puzzle keeps.
fn listen(from: &mut impl Read) -> io::Result<Result<RgbImage, Unfit>> {
    let bad = |what: &str| io::Error::new(io::ErrorKind::InvalidData, what);
    let mut head = [0u8; HELLO.len() + 1 + 2 * size_of::<u32>()];
    from.read_exact(&mut head)?;
    let number = |at: usize| u32::from_le_bytes([head[at], head[at + 1], head[at + 2], head[at + 3]]);
    let (kind, a, b) = (head[HELLO.len()], number(HELLO.len() + 1), number(HELLO.len() + 1 + size_of::<u32>()));
    if head[..HELLO.len()] != HELLO {
        return Err(bad("no answer"));
    }
    let mut take = |len: usize| -> io::Result<Vec<u8>> {
        let mut bytes = vec![0; len];
        from.read_exact(&mut bytes)?;
        if from.read(&mut [0])? != 0 {
            return Err(bad("more than it said"));
        }
        Ok(bytes)
    };
    match kind {
        PICTURE if (1..=KEEP_PX).contains(&a) && (1..=KEEP_PX).contains(&b) => {
            let pixels = take(a as usize * b as usize * 3)?;
            Ok(Ok(RgbImage::from_raw(a, b, pixels).ok_or_else(|| bad("no picture"))?))
        }
        TOO_LARGE | UNUSABLE if a <= MAX_REASON => {
            let text = String::from_utf8_lossy(&take(a as usize)?).into_owned();
            Ok(Err(if kind == TOO_LARGE { Unfit::TooLarge(text) } else { Unfit::Unusable(text) }))
        }
        _ => Err(bad("no answer that makes sense")),
    }
}

/// Reads from a process until `end`, and not a moment longer; hardly longer
/// than until it is called off.
struct Until<'a> {
    from: ChildStdout,
    end: Instant,
    cancel: &'a AtomicBool,
}

impl Read for Until<'_> {
    fn read(&mut self, buf: &mut [u8]) -> io::Result<usize> {
        use rustix::event::{PollFd, PollFlags, Timespec, poll};
        loop {
            let left = self.end.saturating_duration_since(Instant::now());
            if left.is_zero() {
                return Err(io::ErrorKind::TimedOut.into());
            }
            if self.cancel.load(Ordering::Relaxed) {
                return Err(io::Error::other("called off"));
            }
            let left = Timespec::try_from(left.min(LOOK)).map_err(io::Error::other)?;
            match poll(&mut [PollFd::new(&self.from.as_fd(), PollFlags::IN)], Some(&left)) {
                Ok(0) | Err(rustix::io::Errno::INTR) => {}
                // It has something, or ended: reading doesn't wait.
                Ok(_) => return self.from.read(buf),
                Err(e) => return Err(e.into()),
            }
        }
    }
}

/// The process and all it started; gone with this, whatever they were doing.
struct Worker(Child);

impl Drop for Worker {
    fn drop(&mut self) {
        // It leads a group of its own, and isn't waited for yet: the number
        // is still its.
        if let Ok(id) = libc::pid_t::try_from(self.0.id()) {
            // SAFETY: a signal to the group this child was made to lead.
            unsafe { libc::kill(-id, libc::SIGKILL) };
        }
        let _ = self.0.kill();
        let _ = self.0.wait();
    }
}

/// Decodes `path` in a process of its own (blocking), until `cancel` is set.
/// If that can't be, the picture is of no use: it is never decoded here
/// instead. Too large is only what that process says is.
pub(super) fn decode(path: &Path, cancel: &AtomicBool) -> Result<RgbImage, Unfit> {
    let video = mandara_media::is_video(path);
    command(path)
        .and_then(|command| run(command, if video { VIDEO_MEMORY } else { MEMORY }, TIME, cancel))
        .unwrap_or_else(|e| Err(Unfit::Unusable(format!("{}: no process of its own could decode it: {e}", path.display()))))
}

#[cfg(not(test))]
fn command(path: &Path) -> io::Result<Command> {
    let mut command = Command::new(mandara_config::paths::running_image()?);
    command.args([std::ffi::OsStr::new(COMMAND), "--".as_ref(), path.as_os_str()]);
    Ok(command)
}

/// This test program is no `mandara`: its [`tests::worker_entry`] is.
#[cfg(test)]
fn command(path: &Path) -> io::Result<Command> {
    let mut command = Command::new(mandara_config::paths::running_image()?);
    // One thread is no thread to this harness: it would name the test in
    // the middle of the answer.
    command.args(["--exact", "games::jigsaw::worker::tests::worker_entry", "--nocapture", "--test-threads=2"]).env(tests::PATH, path);
    Ok(command)
}

fn run(mut command: Command, memory: u64, time: Duration, cancel: &AtomicBool) -> io::Result<Result<RgbImage, Unfit>> {
    let end = Instant::now() + time;
    let parent = std::process::id();
    command.stdin(Stdio::null()).stdout(Stdio::piped()).stderr(Stdio::null()).process_group(0);
    // SAFETY: only async-signal-safe calls between fork and exec.
    unsafe {
        command.pre_exec(move || {
            limit(MEMORY_LIMIT, memory)?;
            // Out of room, it ends without leaving a copy of itself.
            limit(libc::RLIMIT_CORE as _, 0)?;
            parent_death_signal(libc::SIGKILL, parent)
        });
    }
    let mut worker = Worker(command.spawn()?);
    let from = worker.0.stdout.take().ok_or(io::ErrorKind::BrokenPipe)?;
    let mut from = Until { from, end, cancel };
    #[cfg(test)]
    tests::skip_harness(&mut from)?;
    listen(&mut from)
}

/// What a process sets aside for itself; elsewhere than on Linux all it
/// maps, its program and libraries too.
#[cfg(target_os = "linux")]
const MEMORY_LIMIT: libc::c_int = libc::RLIMIT_DATA as _;
#[cfg(not(target_os = "linux"))]
const MEMORY_LIMIT: libc::c_int = libc::RLIMIT_AS as _;

/// The most this process may ask for. Async-signal-safe: one system call.
fn hard_limit(what: libc::c_int) -> io::Result<u64> {
    let mut now = libc::rlimit { rlim_cur: 0, rlim_max: 0 };
    // SAFETY: `now` outlives the call, which only writes it.
    if unsafe { libc::getrlimit(what as _, &raw mut now) } == -1 { Err(io::Error::last_os_error()) } else { Ok(now.rlim_max as _) }
}

/// Limits this process to `to`, or to less where less is allowed already.
/// Async-signal-safe: two system calls.
fn limit(what: libc::c_int, to: u64) -> io::Result<()> {
    let to = to.min(hard_limit(what)?);
    let to = libc::rlimit { rlim_cur: to as _, rlim_max: to as _ };
    // SAFETY: `to` outlives the call, which only reads it.
    if unsafe { libc::setrlimit(what as _, &raw const to) } == -1 { Err(io::Error::last_os_error()) } else { Ok(()) }
}

#[cfg(test)]
pub(super) mod tests {
    use super::*;

    /// The picture [`worker_entry`] is to decode, or what else it is to do.
    pub const PATH: &str = "MANDARA_TEST_PICTURE";

    /// Not a test by itself: the process of its own that the others start.
    #[test]
    fn worker_entry() {
        let Some(path) = std::env::var_os(PATH) else { return };
        match path.to_str() {
            Some("hang" | "/hang.mp4") => std::thread::sleep(Duration::from_secs(600)),
            // ffprobe, stuck on a video: what a process started, stays.
            Some(note) if note.ends_with(".pid") => {
                let mut child = Command::new("sleep").arg("600").spawn().unwrap();
                std::fs::write(note, child.id().to_string()).unwrap();
                child.wait().unwrap();
            }
            Some("mute") => {}
            Some("chatty") => println!("hello"),
            Some("greedy") => {
                let room = vec![1u8; 256 << 20];
                std::hint::black_box(&room);
                main(Path::new("/nowhere")).unwrap();
            }
            _ => main(Path::new(&path)).unwrap(),
        }
        std::process::exit(0);
    }

    /// What the test program says before the test runs.
    pub fn skip_harness(from: &mut impl Read) -> io::Result<()> {
        let mut last = [0u8; 1];
        let mut line = Vec::new();
        // "running 1 test" ends the second line.
        while !line.ends_with(b"running 1 test\n") {
            from.read_exact(&mut last)?;
            line.push(last[0]);
        }
        Ok(())
    }

    fn told(result: &Result<RgbImage, Unfit>) -> Vec<u8> {
        let mut bytes = Vec::new();
        answer(result, &mut bytes).unwrap();
        bytes
    }

    #[test]
    fn answers_arrive_as_they_were_given() {
        let picture = RgbImage::from_fn(5, 3, |x, y| image::Rgb([x as u8, y as u8, 7]));
        let long = "ك".repeat(900);
        for result in [Ok(picture), Err(Unfit::TooLarge("48 megapixels".into())), Err(Unfit::Unusable(String::new()))] {
            assert_eq!(listen(&mut told(&result).as_slice()).unwrap(), result);
        }
        let cut = listen(&mut told(&Err(Unfit::Unusable(long))).as_slice()).unwrap().unwrap_err();
        assert!(cut.to_string().len() <= 520);
    }

    /// Whoever writes there, nothing but a whole picture of a size a puzzle
    /// keeps is one.
    #[test]
    fn anything_but_a_whole_picture_is_refused() {
        let good = told(&Ok(RgbImage::new(4, 4)));
        assert!(listen(&mut good.as_slice()).is_ok());
        for len in 0..good.len() {
            assert!(listen(&mut &good[..len]).is_err(), "cut off after {len}");
        }
        let mut more = good.clone();
        more.push(0);
        assert!(listen(&mut more.as_slice()).is_err());
        let with = |at: usize, bytes: &[u8]| {
            let mut bad = good.clone();
            bad[at..at + bytes.len()].copy_from_slice(bytes);
            bad
        };
        for bad in [with(0, b"x"), with(8, b"?"), with(9, &0u32.to_le_bytes()), with(9, &u32::MAX.to_le_bytes()), with(13, &(KEEP_PX + 1).to_le_bytes()), with(8, b"l\xff\xff\xff\xff"), with(13, &3u32.to_le_bytes())] {
            assert!(listen(&mut bad.as_slice()).is_err());
        }
    }

    fn try_with(what: &str, memory: u64, time: Duration) -> io::Result<Result<RgbImage, Unfit>> {
        run(command(Path::new(what))?, memory, time, &AtomicBool::new(false))
    }

    fn until(what: impl Fn() -> bool) {
        let end = Instant::now() + Duration::from_secs(20);
        while !what() {
            assert!(Instant::now() < end, "nothing happened");
            std::thread::sleep(Duration::from_millis(5));
        }
    }

    /// Another picture was picked, or the game switched off: a video that
    /// stalls holds nobody up, and leaves nothing running.
    #[test]
    fn called_off_it_ends_at_once_with_all_it_started() {
        let dir = tempfile::tempdir().unwrap();
        let note = dir.path().join("child.pid");
        let cancel = AtomicBool::new(false);
        let runs = |pid: u32| std::fs::read_to_string(format!("/proc/{pid}/stat")).is_ok_and(|s| !s.contains(") Z "));
        std::thread::scope(|s| {
            let picture = s.spawn(|| decode(&note, &cancel));
            let pid = || std::fs::read_to_string(&note).ok()?.parse::<u32>().ok();
            until(|| pid().is_some());
            let pid = pid().unwrap();
            assert!(runs(pid));
            let called_off = Instant::now();
            cancel.store(true, Ordering::Relaxed);
            assert!(matches!(picture.join().unwrap(), Err(Unfit::Unusable(_))));
            assert!(called_off.elapsed() < Duration::from_secs(5));
            until(|| !runs(pid));
        });
    }

    /// A smaller picture wouldn't help: only a size is too large.
    #[test]
    fn a_process_that_fails_does_not_make_a_picture_too_large() {
        for what in ["mute", "chatty"] {
            let e = decode(Path::new(what), &AtomicBool::new(false)).unwrap_err();
            assert!(matches!(e, Unfit::Unusable(_)), "{what}: {e}");
        }
    }

    /// Whoever started the shell may have limited it already.
    #[test]
    fn a_lower_limit_that_is_there_holds() {
        let lowered = |to: u64, path: &Path| {
            let mut command = command(path).unwrap();
            // SAFETY: only async-signal-safe calls between fork and exec.
            unsafe { command.pre_exec(move || limit(MEMORY_LIMIT, to)) };
            run(command, VIDEO_MEMORY, TIME, &AtomicBool::new(false))
        };
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("a.png");
        RgbImage::new(4000, 3000).save(&path).unwrap();
        assert_eq!(lowered(1 << 30, &path).unwrap().unwrap().dimensions(), (1600, 1200));
        // And what doesn't fit in it is too large, said before it is tried.
        assert!(matches!(lowered(ITSELF + (20 << 20), &path), Ok(Err(Unfit::TooLarge(_)))));
    }

    #[test]
    fn a_process_that_takes_too_long_or_too_much_ends() {
        let started = Instant::now();
        assert_eq!(try_with("hang", MEMORY, Duration::from_millis(400)).unwrap_err().kind(), io::ErrorKind::TimedOut);
        assert!(started.elapsed() < Duration::from_secs(20));
        // It gets as far as its answer only with room for it.
        assert!(matches!(try_with("greedy", MEMORY, TIME), Ok(Err(Unfit::Unusable(_)))));
        assert!(try_with("greedy", 128 << 20, TIME).is_err());
        assert!(run(Command::new("/nowhere/mandara"), MEMORY, TIME, &AtomicBool::new(false)).is_err());
    }
}
