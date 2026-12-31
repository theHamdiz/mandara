//! Game controllers as a sign that someone is there.
//!
//! Compositors count keyboards, pointers and touch as input, not
//! controllers, so a game played with one looks like an empty chair. The
//! idle thread opens the controllers once the compositor says nobody is
//! there and lets go of them at the next input: nothing is open, read or
//! woken while you use the computer, and nothing is asked on a timer.
//!
//! Read through the kernel's joystick interface (`/dev/input/js*`), which
//! lists controllers only and which the login session may open. Buttons and
//! sticks say that something moved, never what: it goes nowhere else.

use std::os::fd::{AsFd, BorrowedFd, OwnedFd};
use std::path::{Path, PathBuf};

use rustix::event::epoll;
use rustix::fs::inotify::{self, WatchFlags};
use rustix::io::Errno;

/// Where the kernel lists input devices.
pub(super) const DEVICES: &str = "/dev/input";
/// Controllers watched at once.
const MAX_PADS: usize = 8;
/// Sticks and triggers remembered per controller; more count by any button.
const MAX_AXES: usize = 16;
/// How far a stick has to move to count, of ±32767: a worn one drifts, and
/// must not keep the screens on all night.
const MOVED: u16 = 8192;
/// `struct js_event`: time (4 bytes), value (2), type, number.
const EVENT: usize = 8;
const BUTTON: u8 = 1;
const AXIS: u8 = 2;
/// Set on the events that tell how things are: when a controller is opened,
/// and again after more arrived than the kernel keeps between two reads (64).
const INITIAL: u8 = 0x80;
/// The watch on [`DEVICES`] among the epoll tokens; controllers have theirs.
const ADDED: u64 = u64::MAX;

/// What the watched devices said.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Seen {
    /// A button or a clear stick movement.
    Activity,
    /// Something, but nobody's hand: a drifting stick, a new controller.
    Noise,
}

/// How a controller was last seen.
#[derive(Default)]
struct Known {
    /// Where each stick was first.
    axes: [Option<i16>; MAX_AXES],
    /// The buttons told of, and those held: a bit each, the first 128.
    buttons: u128,
    held: u128,
}

struct Pad {
    number: u32,
    device: OwnedFd,
    known: Known,
}

pub(super) struct Controllers {
    directory: PathBuf,
    pads: Vec<Pad>,
    /// Tells when a controller is connected meanwhile.
    added: Option<OwnedFd>,
    ready: OwnedFd,
}

impl Controllers {
    pub fn open(directory: &Path) -> rustix::io::Result<Self> {
        let ready = epoll::create(epoll::CreateFlags::CLOEXEC)?;
        // New devices appear first and may be opened a moment later (ATTRIB).
        let added = inotify::init(inotify::CreateFlags::NONBLOCK | inotify::CreateFlags::CLOEXEC)
            .and_then(|fd| {
                inotify::add_watch(&fd, directory, WatchFlags::CREATE | WatchFlags::ATTRIB)?;
                epoll::add(&ready, &fd, epoll::EventData::new_u64(ADDED), epoll::EventFlags::IN)?;
                Ok(fd)
            })
            .ok();
        let mut this = Self { directory: directory.into(), pads: Vec::new(), added, ready };
        this.scan();
        Ok(this)
    }

    /// Opens the controllers that aren't yet. One that can't be is another
    /// seat's, or not ready.
    fn scan(&mut self) {
        let Ok(entries) = std::fs::read_dir(&self.directory) else { return };
        for entry in entries.flatten() {
            let name = entry.file_name();
            let Some(number) = name.to_str().and_then(|n| n.strip_prefix("js")).and_then(|n| n.parse::<u32>().ok()) else { continue };
            if self.pads.len() >= MAX_PADS || self.pads.iter().any(|pad| pad.number == number) {
                continue;
            }
            use rustix::fs::{Mode, OFlags};
            let Ok(device) = rustix::fs::open(entry.path(), OFlags::RDONLY | OFlags::NONBLOCK | OFlags::CLOEXEC, Mode::empty()) else { continue };
            if epoll::add(&self.ready, &device, epoll::EventData::new_u64(number.into()), epoll::EventFlags::IN).is_ok() {
                self.pads.push(Pad { number, device, known: Known::default() });
            }
        }
    }

    /// Reads whatever arrived.
    pub fn read(&mut self) -> Seen {
        let mut buffer = [0u8; EVENT * 64];
        let mut seen = Seen::Noise;
        let before = self.pads.len();
        self.pads.retain_mut(|pad| {
            loop {
                match rustix::io::read(&pad.device, &mut buffer) {
                    // Unplugged.
                    Ok(0) => return false,
                    Ok(n) => {
                        if pad.known.used(&buffer[..n]) {
                            seen = Seen::Activity;
                            return true;
                        }
                    }
                    Err(Errno::INTR) => {}
                    Err(Errno::AGAIN) => return true,
                    Err(_) => return false,
                }
            }
        });
        // Last, and after one went too: the one plugged in instead takes its
        // name.
        let mut scan = self.pads.len() < before;
        if let Some(added) = &self.added {
            while rustix::io::read(added, &mut buffer).is_ok_and(|n| n > 0) {
                scan = true;
            }
        }
        if scan {
            self.scan();
        }
        seen
    }
}

impl AsFd for Controllers {
    /// Readable once a controller has something to say.
    fn as_fd(&self) -> BorrowedFd<'_> {
        self.ready.as_fd()
    }
}

impl Known {
    /// Whether `events` show a hand on the controller.
    fn used(&mut self, events: &[u8]) -> bool {
        let mut used = false;
        for event in events.as_chunks::<EVENT>().0 {
            let value = i16::from_ne_bytes([event[4], event[5]]);
            let (kind, number) = (event[6], event[7]);
            used |= match kind & !INITIAL {
                BUTTON => {
                    let bit = 1u128.checked_shl(number.into()).unwrap_or(0);
                    let (known, held) = (self.buttons & bit != 0, self.held & bit != 0);
                    self.buttons |= bit;
                    self.held = if value == 0 { self.held & !bit } else { self.held | bit };
                    kind & INITIAL == 0 || (known && held != (value != 0))
                }
                AXIS => self.axes.get_mut(usize::from(number)).is_some_and(|first| value.abs_diff(*first.get_or_insert(value)) > MOVED),
                _ => false,
            };
        }
        used
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::Write as _;

    fn event(value: i16, kind: u8, number: u8) -> [u8; EVENT] {
        let [a, b] = value.to_ne_bytes();
        [0, 0, 0, 0, a, b, kind, number]
    }

    #[test]
    fn buttons_and_clear_movements_count_and_drift_does_not() {
        let mut known = Known::default();
        // How it lies on the table: a trigger at its end, a held button.
        let opened = [event(-32767, AXIS | INITIAL, 2), event(300, AXIS | INITIAL, 0), event(1, BUTTON | INITIAL, 4)].concat();
        assert!(!known.used(&opened));
        for drift in [900, -1200, 4000, 300] {
            assert!(!known.used(&event(drift, AXIS, 0)));
        }
        assert!(known.used(&event(20_000, AXIS, 0)));
        assert!(known.used(&event(32767, AXIS, 2)), "a trigger pulled");
        assert!(known.used(&event(1, BUTTON, 0)));
        assert!(known.used(&event(0, BUTTON, 0)), "and let go");
        // Told how things are again, after too much arrived to keep: only
        // what changed counts.
        assert!(!known.used(&event(1, BUTTON | INITIAL, 4)));
        assert!(known.used(&event(0, BUTTON | INITIAL, 4)));
        assert!(!known.used(&event(1, BUTTON | INITIAL, 7)), "never told of before");
        assert!(!known.used(&event(1, BUTTON | INITIAL, 200)));
        assert!(known.used(&event(1, BUTTON, 200)));
        // An axis not seen before has nothing to be compared with yet; one
        // past the last remembered, and half an event, are left out.
        assert!(!known.used(&event(32767, AXIS, 5)));
        assert!(!known.used(&event(32767, AXIS, 200)));
        assert!(!known.used(&event(1, BUTTON, 0)[..5]));
    }

    /// Named pipes stand in for controllers.
    #[test]
    fn controllers_are_found_read_and_let_go_of() {
        let dir = tempfile::tempdir().unwrap();
        let plug = |name: &str| {
            let path = dir.path().join(name);
            rustix::fs::mknodat(rustix::fs::CWD, &path, rustix::fs::FileType::Fifo, rustix::fs::Mode::from_raw_mode(0o600), 0).unwrap();
            std::fs::OpenOptions::new().read(true).write(true).open(path).unwrap()
        };
        let waiting = |c: &Controllers| {
            let mut fds = [rustix::event::PollFd::new(c, rustix::event::PollFlags::IN)];
            rustix::event::poll(&mut fds, Some(&rustix::time::Timespec::default())).unwrap() > 0
        };
        // A keyboard is none of ours.
        let mut keyboard = plug("event0");
        keyboard.write_all(&event(1, BUTTON, 0)).unwrap();
        let mut first = plug("js0");
        let mut controllers = Controllers::open(dir.path()).unwrap();
        assert_eq!(controllers.pads.len(), 1);
        assert!(!waiting(&controllers));

        first.write_all(&event(100, AXIS | INITIAL, 0)).unwrap();
        assert!(waiting(&controllers));
        assert_eq!(controllers.read(), Seen::Noise);
        assert!(!waiting(&controllers), "all of it was read");
        first.write_all(&event(1, BUTTON, 3)).unwrap();
        assert_eq!(controllers.read(), Seen::Activity);

        // Connected meanwhile.
        let mut second = plug("js1");
        assert!(waiting(&controllers));
        assert_eq!(controllers.read(), Seen::Noise);
        assert_eq!(controllers.pads.len(), 2);
        second.write_all(&event(1, BUTTON, 0)).unwrap();
        assert!(waiting(&controllers));
        assert_eq!(controllers.read(), Seen::Activity);

        // Unplugged: gone, and quiet.
        drop(first);
        std::fs::remove_file(dir.path().join("js0")).unwrap();
        assert_eq!(controllers.read(), Seen::Noise);
        assert_eq!(controllers.pads.len(), 1);
        assert!(!waiting(&controllers));

        // Another one under the same name, both told in one read.
        drop(second);
        std::fs::remove_file(dir.path().join("js1")).unwrap();
        let mut again = plug("js1");
        assert_eq!(controllers.read(), Seen::Noise);
        assert_eq!(controllers.pads.len(), 1);
        again.write_all(&event(1, BUTTON, 0)).unwrap();
        assert_eq!(controllers.read(), Seen::Activity);
    }

    #[test]
    fn a_computer_without_input_devices_is_fine() {
        let mut none = Controllers::open(Path::new("/nonexistent/input")).unwrap();
        assert_eq!(none.read(), Seen::Noise);
    }
}
