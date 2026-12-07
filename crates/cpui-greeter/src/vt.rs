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
//! console VT.

use std::io::Write as _;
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

/// Puts `/dev/tty` into graphics mode and blanks it when it is a console VT.
pub fn prepare() -> bool {
    let Ok(mut tty) = std::fs::OpenOptions::new().read(true).write(true).open("/dev/tty") else {
        return false;
    };
    prepare_with(&SystemVtOps, tty.as_raw_fd(), &mut tty)
}

/// Low-level VT operations kept separate so preparation can be tested without
/// opening a real console or issuing an ioctl.
trait VtOps {
    fn is_console_vt(&self, fd: std::os::fd::RawFd) -> bool;
    fn set_graphics_mode(&self, fd: std::os::fd::RawFd) -> bool;
}

struct SystemVtOps;

impl VtOps for SystemVtOps {
    fn is_console_vt(&self, fd: std::os::fd::RawFd) -> bool {
        is_console_vt(fd)
    }

    fn set_graphics_mode(&self, fd: std::os::fd::RawFd) -> bool {
        set_graphics_mode(fd)
    }
}

fn prepare_with(ops: &impl VtOps, fd: std::os::fd::RawFd, tty: &mut impl std::io::Write) -> bool {
    if !enter_graphics(ops, fd) {
        return false;
    }
    let _ = tty.write_all(b"\x1b[H\x1b[2J\x1b[3J\x1b[?25l");
    let _ = tty.flush();
    true
}

/// Clears and hides the cursor on a real console VT only. Returns whether a
/// VT was touched — so calls from a pty or developer terminal do nothing.
pub fn blank_if_vt() -> bool {
    let Ok(mut tty) = std::fs::OpenOptions::new().read(true).write(true).open("/dev/tty") else {
        return false;
    };
    if !is_console_vt(tty.as_raw_fd()) {
        return false;
    }
    let _ = tty.write_all(b"\x1b[H\x1b[2J\x1b[3J\x1b[?25l");
    let _ = tty.flush();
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

#[cfg(any(target_os = "linux", target_os = "freebsd"))]
fn set_graphics_mode(fd: std::os::fd::RawFd) -> bool {
    // SAFETY: KDSETMODE takes the mode by value.
    unsafe { libc::ioctl(fd, KDSETMODE as _, KD_GRAPHICS) == 0 }
}

#[cfg(not(any(target_os = "linux", target_os = "freebsd")))]
fn set_graphics_mode(_fd: std::os::fd::RawFd) -> bool {
    false
}

fn enter_graphics(ops: &impl VtOps, fd: std::os::fd::RawFd) -> bool {
    ops.is_console_vt(fd) && ops.set_graphics_mode(fd)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[derive(Default)]
    struct RecordingTty {
        writes: Vec<u8>,
    }

    impl std::io::Write for RecordingTty {
        fn write(&mut self, bytes: &[u8]) -> std::io::Result<usize> {
            self.writes.extend_from_slice(bytes);
            Ok(bytes.len())
        }

        fn flush(&mut self) -> std::io::Result<()> {
            Ok(())
        }
    }

    struct FailingSetMode;

    impl VtOps for FailingSetMode {
        fn is_console_vt(&self, _fd: std::os::fd::RawFd) -> bool {
            true
        }

        fn set_graphics_mode(&self, _fd: std::os::fd::RawFd) -> bool {
            false
        }
    }

    #[test]
    fn failed_graphics_ioctl_does_not_claim_preparation_or_blank() {
        let mut tty = RecordingTty::default();
        assert!(!prepare_with(&FailingSetMode, 0, &mut tty));
        assert!(tty.writes.is_empty());
    }

    #[test]
    fn blanking_is_safe_without_a_console_vt() {
        // On a developer's console VT, prepare() would really switch the mode
        // and blank their screen. CI runs on a pty; skip the real-VT case.
        let on_console = std::fs::OpenOptions::new()
            .read(true)
            .write(true)
            .open("/dev/tty")
            .is_ok_and(|tty| is_console_vt(tty.as_raw_fd()));
        if on_console {
            return;
        }
        let _ = blank_if_vt();
        assert!(!prepare());
    }

    #[cfg(target_os = "freebsd")]
    #[test]
    fn freebsd_kd_request_encodings_match_consio() {
        // _IOR('K', 9, int) and _IOWINT('K', 10) from sys/consio.h / ioccom.h.
        assert_eq!(KDGETMODE, 0x4004_4B09);
        assert_eq!(KDSETMODE, 0x2004_4B0A);
    }
}
