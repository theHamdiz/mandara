//! Writing into pipes other programs read from: one that stops reading, or
//! never starts, must not hold a thread for good.

use std::io::{self, ErrorKind, Read};
use std::os::fd::AsFd;
use std::time::{Duration, Instant};

use rustix::event::{PollFd, PollFlags, Timespec, poll};
use rustix::fs::{OFlags, fcntl_getfl, fcntl_setfl};

/// Bytes handed to a pipe at a time (what a pipe holds).
const CHUNK: usize = 64 * 1024;

/// How long the reader gets.
#[derive(Clone, Copy)]
pub(crate) enum Patience {
    /// To take everything.
    InAll(Duration),
    /// To take anything more.
    Between(Duration),
}

/// Writes all of `source` to `pipe` (made non-blocking), or fails with
/// `TimedOut` once the reader used up its `patience`.
pub(crate) fn feed(pipe: impl AsFd, source: &mut dyn Read, patience: Patience) -> io::Result<()> {
    let pipe = pipe.as_fd();
    fcntl_setfl(pipe, fcntl_getfl(pipe)? | OFlags::NONBLOCK)?;
    let (Patience::InAll(time) | Patience::Between(time)) = patience;
    let mut deadline = Instant::now() + time;
    let mut chunk = vec![0; CHUNK];
    loop {
        let read = match source.read(&mut chunk) {
            Ok(0) => return Ok(()),
            Ok(n) => n,
            Err(e) if e.kind() == ErrorKind::Interrupted => continue,
            Err(e) => return Err(e),
        };
        let mut rest = &chunk[..read];
        while !rest.is_empty() {
            match rustix::io::write(pipe, rest) {
                Ok(n) => {
                    rest = &rest[n..];
                    if matches!(patience, Patience::Between(_)) {
                        deadline = Instant::now() + time;
                    }
                }
                Err(rustix::io::Errno::INTR) => {}
                Err(rustix::io::Errno::AGAIN) => {
                    let left = deadline.saturating_duration_since(Instant::now());
                    if left.is_zero() {
                        return Err(ErrorKind::TimedOut.into());
                    }
                    let wait = Timespec { tv_sec: left.as_secs() as i64, tv_nsec: i64::from(left.subsec_nanos()) };
                    match poll(&mut [PollFd::new(&pipe, PollFlags::OUT)], Some(&wait)) {
                        Ok(_) | Err(rustix::io::Errno::INTR) => {}
                        Err(e) => return Err(e.into()),
                    }
                }
                Err(e) => return Err(e.into()),
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const SHORT: Duration = Duration::from_millis(100);
    const LONG: Duration = Duration::from_secs(20);

    #[test]
    fn a_pipe_nobody_reads_times_out_and_a_reader_gets_everything() {
        let big = vec![7u8; 4 << 20];
        for patience in [Patience::InAll, Patience::Between] {
            let (stuck, pipe) = io::pipe().unwrap();
            assert_eq!(feed(&pipe, &mut &big[..], patience(SHORT)).unwrap_err().kind(), ErrorKind::TimedOut);
            drop(stuck);
            let (mut reader, pipe) = io::pipe().unwrap();
            let taken = std::thread::spawn(move || {
                let mut all = Vec::new();
                reader.read_to_end(&mut all).unwrap();
                all
            });
            feed(&pipe, &mut &big[..], patience(LONG)).unwrap();
            drop(pipe);
            assert!(taken.join().unwrap() == big);
            let (gone, pipe) = io::pipe().unwrap();
            drop(gone);
            assert_eq!(feed(&pipe, &mut &big[..], patience(LONG)).unwrap_err().kind(), ErrorKind::BrokenPipe);
        }
    }

    /// A signal during a read of the source is no reason to stop.
    #[test]
    fn an_interrupted_read_is_tried_again() {
        struct Interrupted(bool, &'static [u8]);
        impl Read for Interrupted {
            fn read(&mut self, out: &mut [u8]) -> io::Result<usize> {
                if std::mem::replace(&mut self.0, true) { self.1.read(out) } else { Err(ErrorKind::Interrupted.into()) }
            }
        }
        let (mut reader, pipe) = io::pipe().unwrap();
        feed(&pipe, &mut Interrupted(false, b"all of it"), Patience::InAll(LONG)).unwrap();
        drop(pipe);
        let mut got = String::new();
        reader.read_to_string(&mut got).unwrap();
        assert_eq!(got, "all of it");
    }
}
