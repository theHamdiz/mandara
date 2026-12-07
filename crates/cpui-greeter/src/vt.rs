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
pub fn prepare() {
    let Ok(mut tty) = std::fs::OpenOptions::new().read(true).write(true).open("/dev/tty") else {
        return;
    };
    if !enter_graphics(tty.as_raw_fd()) {
        return;
    }
    let _ = tty.write_all(b"\x1b[H\x1b[2J\x1b[3J\x1b[?25l");
    let _ = tty.flush();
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
fn enter_graphics(fd: std::os::fd::RawFd) -> bool {
    if !is_console_vt(fd) {
        return false;
    }
    // SAFETY: KDSETMODE takes the mode by value.
    let _ = unsafe { libc::ioctl(fd, KDSETMODE as _, KD_GRAPHICS) };
    true
}

#[cfg(not(any(target_os = "linux", target_os = "freebsd")))]
fn enter_graphics(_fd: std::os::fd::RawFd) -> bool {
    false
}

#[cfg(test)]
mod tests {
    use super::*;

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
        prepare();
    }

    #[cfg(target_os = "freebsd")]
    #[test]
    fn freebsd_kd_request_encodings_match_consio() {
        // _IOR('K', 9, int) and _IOWINT('K', 10) from sys/consio.h / ioccom.h.
        assert_eq!(KDGETMODE, 0x4004_4B09);
        assert_eq!(KDSETMODE, 0x2004_4B0A);
    }
}
