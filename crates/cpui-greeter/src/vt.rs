//! Console VT helpers copied from `mandara-services::vt` (GPUI-free).
//!
//! Shared by the login screen and the shell: greetd puts the VT back into text
//! mode before a session starts, so entering graphics mode and blanking hides
//! the flash of a login prompt.
//!
//! Both need the same trick at different moments: greetd puts the VT back
//! into text mode before a session starts, and logind switches it back on
//! reboot or shutdown. A console left in text mode briefly shows a login
//! prompt, kernel messages or a cursor where the graphical session should
//! be. Entering graphics mode and blanking the console hides that.
//!
//! Every operation is best effort: a pty, a missing or unsupported device,
//! or a process without permission is left alone. Nothing here changes a
//! user's configuration or writes to the real screen unless `/dev/tty` is a
//! console VT. The low-level operations live behind [`Vt`] so tests can inject
//! a recorder and never open a console VT or issue a real ioctl.

use std::fs::File;
use std::io::{self, Write as _};
use std::os::fd::AsRawFd as _;

/// `KDGETMODE` / `KDSETMODE` request numbers. Stored as `u64` and cast at the
/// call site: glibc's `ioctl` takes `c_ulong`, musl's takes `i32`.
#[cfg(target_os = "linux")]
const KDGETMODE: u64 = 0x4B3B;
#[cfg(target_os = "linux")]
const KDSETMODE: u64 = 0x4B3A;

/// FreeBSD `sys/consio.h`: `KDGETMODE = _IOR('K', 9, int)`,
/// `KDSETMODE = _IOWINT('K', 10)`.
#[cfg(target_os = "freebsd")]
const KDGETMODE: u64 = 0x4004_4B09;
#[cfg(target_os = "freebsd")]
const KDSETMODE: u64 = 0x2004_4B0A;

/// Graphics mode: the VT does not draw a text console (same value on Linux
/// and FreeBSD).
#[cfg(any(target_os = "linux", target_os = "freebsd"))]
const KD_GRAPHICS: libc::c_int = 0x01;

/// The low-level console operations used by [`prepare_with`] and
/// [`blank_if_vt_with`]. [`SystemVt`] is the real `/dev/tty` implementation;
/// tests inject a fake that records what would have happened.
pub trait Vt {
    /// Opens the console. On real hardware this is `/dev/tty`; a fake can
    /// return a scratch file.
    fn open(&self) -> io::Result<File>;
    /// True when the open file is a console VT (not a pty).
    fn is_console(&self, tty: &File) -> bool;
    /// Result of entering graphics mode (`KDSETMODE`): false on failure.
    fn set_graphics(&self, tty: &File) -> bool;
    /// Clears and hides the cursor on the console.
    fn clear(&self, tty: &File);
}

/// Real console operations.
pub struct SystemVt;

impl Vt for SystemVt {
    fn open(&self) -> io::Result<File> {
        std::fs::OpenOptions::new().read(true).write(true).open("/dev/tty")
    }

    fn is_console(&self, tty: &File) -> bool {
        is_console_vt(tty.as_raw_fd())
    }

    fn set_graphics(&self, tty: &File) -> bool {
        #[cfg(any(target_os = "linux", target_os = "freebsd"))]
        {
            // SAFETY: KDSETMODE takes the mode by value. A failed ioctl must
            // not be reported as a successful switch.
            unsafe { libc::ioctl(tty.as_raw_fd(), KDSETMODE as _, KD_GRAPHICS) == 0 }
        }
        #[cfg(not(any(target_os = "linux", target_os = "freebsd")))]
        {
            let _ = tty;
            false
        }
    }

    fn clear(&self, tty: &File) {
        let mut out = tty;
        let _ = out.write_all(b"\x1b[H\x1b[2J\x1b[3J\x1b[?25l");
        let _ = out.flush();
    }
}

/// Puts `/dev/tty` into graphics mode and blanks it when it is a console VT.
/// Returns whether the VT switch succeeded; a failed switch never blanks.
pub fn prepare() -> bool {
    prepare_with(&SystemVt)
}

/// Same as [`prepare`], with injectable low-level VT operations.
pub fn prepare_with(vt: &impl Vt) -> bool {
    let Ok(tty) = vt.open() else {
        return false;
    };
    if !enter_graphics(&tty, vt) {
        return false;
    }
    vt.clear(&tty);
    true
}

/// Clears and hides the cursor on a real console VT only. Returns whether a
/// VT was touched — so calls from a pty or developer terminal do nothing.
pub fn blank_if_vt() -> bool {
    blank_if_vt_with(&SystemVt)
}

/// Same as [`blank_if_vt`], with injectable low-level VT operations.
pub fn blank_if_vt_with(vt: &impl Vt) -> bool {
    let Ok(tty) = vt.open() else {
        return false;
    };
    if !vt.is_console(&tty) {
        return false;
    }
    vt.clear(&tty);
    true
}

#[cfg(any(target_os = "linux", target_os = "freebsd"))]
fn is_console_vt(fd: std::os::fd::RawFd) -> bool {
    let mut mode: libc::c_int = 0;
    // SAFETY: KDGETMODE writes one int; failure means not a console VT.
    unsafe { libc::ioctl(fd, KDGETMODE as _, &mut mode) == 0 }
}

#[cfg(not(any(target_os = "linux", target_os = "freebsd")))]
fn is_console_vt(_fd: std::os::fd::RawFd) -> bool {
    false
}

/// Enters graphics mode only on a console VT, and only if the switch worked.
fn enter_graphics(tty: &File, vt: &impl Vt) -> bool {
    if !vt.is_console(tty) {
        return false;
    }
    vt.set_graphics(tty)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::cell::RefCell;
    use std::rc::Rc;

    #[derive(Default)]
    struct FakeVt {
        console: bool,
        switch_ok: bool,
        opens: Rc<RefCell<u32>>,
        clears: Rc<RefCell<u32>>,
    }

    impl FakeVt {
        fn new(console: bool, switch_ok: bool) -> (Self, Rc<RefCell<u32>>) {
            let clears = Rc::new(RefCell::new(0));
            (
                Self { console, switch_ok, opens: Rc::new(RefCell::new(0)), clears: clears.clone() },
                clears,
            )
        }
    }

    impl Vt for FakeVt {
        fn open(&self) -> io::Result<File> {
            *self.opens.borrow_mut() += 1;
            // A scratch file, never a console VT.
            tempfile::tempfile()
        }

        fn is_console(&self, _tty: &File) -> bool {
            self.console
        }

        fn set_graphics(&self, _tty: &File) -> bool {
            self.switch_ok
        }

        fn clear(&self, _tty: &File) {
            *self.clears.borrow_mut() += 1;
        }
    }

    #[test]
    fn prepare_reports_success_and_blanks_after_a_successful_switch() {
        let (vt, clears) = FakeVt::new(true, true);
        assert!(prepare_with(&vt));
        assert_eq!(*vt.opens.borrow(), 1);
        assert_eq!(*clears.borrow(), 1);
    }

    #[test]
    fn failed_kdsetmode_is_not_success_and_does_not_blank() {
        // The injected `set_graphics` returns false exactly where the real
        // implementation checks the KDSETMODE ioctl result.
        let (vt, clears) = FakeVt::new(true, false);
        assert!(!prepare_with(&vt), "a failed VT switch must not claim success");
        assert_eq!(*clears.borrow(), 0, "no post-switch blanking after a failure");
    }

    #[test]
    fn prepare_is_a_noop_off_a_console_vt() {
        let (vt, clears) = FakeVt::new(false, true);
        assert!(!prepare_with(&vt));
        assert_eq!(*vt.opens.borrow(), 1);
        assert_eq!(*clears.borrow(), 0);
    }

    #[test]
    fn blanking_touches_only_a_console_vt() {
        let (console, clears) = FakeVt::new(true, true);
        assert!(blank_if_vt_with(&console));
        assert_eq!(*clears.borrow(), 1);
        let (pty, clears) = FakeVt::new(false, true);
        assert!(!blank_if_vt_with(&pty));
        assert_eq!(*clears.borrow(), 0);
    }

    #[cfg(target_os = "freebsd")]
    #[test]
    fn freebsd_kd_request_encodings_match_consio() {
        // _IOR('K', 9, int) and _IOWINT('K', 10) from sys/consio.h / ioccom.h.
        assert_eq!(KDGETMODE, 0x4004_4B09);
        assert_eq!(KDSETMODE, 0x2004_4B0A);
    }
}
