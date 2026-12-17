//! The console VT behind Mandara Login and the desktop.
//!
//! The kernel's text console shows whenever nobody draws in graphics mode:
//! greetd puts the VT back into text mode before every session, and logind
//! does the same when a compositor exits (signing out) or the machine goes
//! down. Whatever was printed there then shows: kernel messages, compositor
//! logs, a blinking cursor.
//!
//! So at every moment the VT can be in text mode, Mandara leaves it empty,
//! without a cursor, and filled with the login screen's own colour
//! ([`blank_bytes`]): the greeter right before it exits, the session
//! handoff, the shell before it signs out or powers off, and greetd's
//! drop-in when greetd (re)starts. A text session chosen at the login
//! screen gets its console back instead ([`text_bytes`]).
//!
//! Every write is best effort and only ever reaches a real console VT
//! (`KDGETMODE` succeeds): a pty, a developer terminal, a missing device or
//! a refused open is left alone. Writes go through the [`Console`] trait so
//! tests use a recording fake.

use std::io::Write;
use std::os::fd::{AsRawFd as _, RawFd};
use std::sync::OnceLock;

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

/// Reset attributes, home, clear the screen and its scrollback.
const CLEAR: &[u8] = b"\x1b[0m\x1b[H\x1b[2J\x1b[3J";
/// Hide the cursor.
const HIDE_CURSOR: &[u8] = b"\x1b[?25l";
/// Linux console: set palette entry 0, the default background, to
/// `rrggbb` (`OSC P n rr gg bb`).
const SET_BACKGROUND: &[u8] = b"\x1b]P0";
/// Home and clear again, so every cell takes the new default background.
const REPAINT: &[u8] = b"\x1b[H\x1b[2J";

/// The text console the bytes are for.
#[derive(Copy, Clone, Debug, PartialEq, Eq)]
pub enum ConsoleKind {
    /// The Linux console: understands the palette sequences.
    Linux,
    /// FreeBSD's vt(4): no palette sequences, so it is only cleared.
    FreeBsd,
}

impl ConsoleKind {
    /// The console of the system this runs on.
    pub const fn host() -> ConsoleKind {
        if cfg!(target_os = "freebsd") { ConsoleKind::FreeBsd } else { ConsoleKind::Linux }
    }
}

/// An opaque sRGB colour for the console.
#[derive(Copy, Clone, Debug, PartialEq, Eq, Default)]
pub struct Rgb {
    pub r: u8,
    pub g: u8,
    pub b: u8,
}

impl Rgb {
    pub const BLACK: Rgb = Rgb { r: 0, g: 0, b: 0 };

    /// Lower-case `rrggbb`, as the console's palette sequence takes it.
    fn hex(self) -> [u8; 6] {
        const DIGITS: &[u8; 16] = b"0123456789abcdef";
        let mut out = [0; 6];
        for (i, v) in [self.r, self.g, self.b].into_iter().enumerate() {
            out[2 * i] = DIGITS[usize::from(v >> 4)];
            out[2 * i + 1] = DIGITS[usize::from(v & 0xf)];
        }
        out
    }
}

/// The bytes that leave a console empty, without a cursor, and (on Linux)
/// filled with `fill`: clear and home, hide the cursor, make palette entry
/// 0 (the default background) `fill`, then clear again so every cell takes
/// it.
pub fn blank_bytes(fill: Rgb, kind: ConsoleKind) -> Vec<u8> {
    let mut out = Vec::with_capacity(CLEAR.len() + HIDE_CURSOR.len() + SET_BACKGROUND.len() + 6 + REPAINT.len());
    out.extend_from_slice(CLEAR);
    out.extend_from_slice(HIDE_CURSOR);
    if kind == ConsoleKind::Linux {
        out.extend_from_slice(SET_BACKGROUND);
        out.extend_from_slice(&fill.hex());
        out.extend_from_slice(REPAINT);
    }
    out
}

/// The bytes that hand a console back to a text login: the kernel's own
/// palette (Linux `OSC R`), a cleared screen and a visible cursor.
pub fn text_bytes(kind: ConsoleKind) -> &'static [u8] {
    match kind {
        ConsoleKind::Linux => b"\x1b]R\x1b[0m\x1b[H\x1b[2J\x1b[?25h",
        ConsoleKind::FreeBsd => b"\x1b[0m\x1b[H\x1b[2J\x1b[?25h",
    }
}

/// A terminal device bytes are written to.
pub trait Console: Write {
    /// Whether this is a real console VT (`KDGETMODE` succeeds).
    fn is_console_vt(&self) -> bool;
    /// Switches the VT into graphics mode (best effort).
    fn enter_graphics(&self);
}

/// Writes `bytes` to `console` when it is a console VT, then enters
/// graphics mode when `graphics` is set. Returns whether a VT was touched:
/// anything else (a pty, a pipe) is never written to.
pub fn paint(console: &mut impl Console, bytes: &[u8], graphics: bool) -> bool {
    if !console.is_console_vt() {
        return false;
    }
    let _ = console.write_all(bytes);
    let _ = console.flush();
    if graphics {
        console.enter_graphics();
    }
    true
}

/// A terminal device opened for writing.
pub struct Tty(std::fs::File);

impl Tty {
    /// Opens `path` without making it the controlling terminal and without
    /// blocking (a console stopped with Ctrl+S must never hang a sign-out).
    fn open(path: &str) -> Option<Tty> {
        use std::os::unix::fs::OpenOptionsExt as _;
        std::fs::OpenOptions::new().read(true).write(true).custom_flags(libc::O_NOCTTY | libc::O_NONBLOCK | libc::O_CLOEXEC).open(path).ok().map(Tty)
    }

    /// This process's controlling terminal (`/dev/tty`).
    pub fn controlling() -> Option<Tty> {
        Self::open("/dev/tty")
    }

    /// The session's VT: the controlling terminal when it is a console VT,
    /// else the VT logind gave the session (`$XDG_VTNR`, which logind hands
    /// to the session's user).
    pub fn session() -> Option<Tty> {
        Self::controlling().filter(Console::is_console_vt).or_else(|| Self::vt(std::env::var("XDG_VTNR").ok()?.trim().parse().ok()?))
    }

    /// VT `n` (`/dev/ttyN`; FreeBSD `/dev/ttyv<n-1>` in hex).
    pub fn vt(n: u32) -> Option<Tty> {
        Self::open(&vt_path(n)?)
    }
}

/// The device of VT `n`, counted from 1 like `XDG_VTNR` and greetd.
pub fn vt_path(n: u32) -> Option<String> {
    if n == 0 {
        return None;
    }
    Some(if cfg!(target_os = "freebsd") { format!("/dev/ttyv{:x}", n - 1) } else { format!("/dev/tty{n}") })
}

impl Write for Tty {
    fn write(&mut self, buf: &[u8]) -> std::io::Result<usize> {
        self.0.write(buf)
    }

    fn flush(&mut self) -> std::io::Result<()> {
        self.0.flush()
    }
}

impl Console for Tty {
    fn is_console_vt(&self) -> bool {
        is_console_vt(self.0.as_raw_fd())
    }

    fn enter_graphics(&self) {
        enter_graphics(self.0.as_raw_fd());
    }
}

#[cfg(any(target_os = "linux", target_os = "freebsd"))]
fn is_console_vt(fd: RawFd) -> bool {
    let mut mode: libc::c_int = 0;
    // SAFETY: KDGETMODE writes one int; failure means not a console VT.
    unsafe { libc::ioctl(fd, KDGETMODE as _, &mut mode) == 0 }
}

#[cfg(not(any(target_os = "linux", target_os = "freebsd")))]
fn is_console_vt(_fd: RawFd) -> bool {
    false
}

#[cfg(any(target_os = "linux", target_os = "freebsd"))]
fn enter_graphics(fd: RawFd) {
    // SAFETY: KDSETMODE takes the mode by value. Only the VT's controlling
    // process (or CAP_SYS_TTY_CONFIG) may: a refusal leaves the mode alone.
    let _ = unsafe { libc::ioctl(fd, KDSETMODE as _, KD_GRAPHICS) };
}

#[cfg(not(any(target_os = "linux", target_os = "freebsd")))]
fn enter_graphics(_fd: RawFd) {}

/// Where the console's fill colour comes from: the login screen's base
/// colour, read by whoever links Mandara Login (the `mandara` binary
/// registers it at start). Black until then.
static FILL_SOURCE: OnceLock<fn() -> Rgb> = OnceLock::new();

/// Registers how to read the console's fill colour (first call wins).
pub fn set_fill_source(source: fn() -> Rgb) {
    let _ = FILL_SOURCE.set(source);
}

/// The console's fill colour: what the login screen shows as its base, or
/// black. Reads a small system file: call it off the UI thread.
pub fn fill() -> Rgb {
    FILL_SOURCE.get().map_or(Rgb::BLACK, |source| source())
}

/// The session handoff: blanks the controlling terminal with `fill` and
/// switches it to graphics mode, when it is a console VT.
pub fn prepare(fill: Rgb) -> bool {
    Tty::controlling().is_some_and(|mut tty| paint(&mut tty, &blank_bytes(fill, ConsoleKind::host()), true))
}

/// Before a session ends (sign-out, restart, power-off): blanks the
/// session's VT with `fill`, switching it to graphics mode when `graphics`
/// is set. The compositor still draws meanwhile; this is what shows once
/// logind puts the VT back into text mode.
pub fn session_end(fill: Rgb, graphics: bool) -> bool {
    Tty::session().is_some_and(|mut tty| paint(&mut tty, &blank_bytes(fill, ConsoleKind::host()), graphics))
}

/// A text session chosen at the login screen: the console gets its own
/// palette and cursor back.
pub fn hand_to_text() -> bool {
    Tty::session().is_some_and(|mut tty| paint(&mut tty, text_bytes(ConsoleKind::host()), false))
}

/// Blanks VT `n` with `fill` (greetd's drop-in, as root).
pub fn blank_vt(n: u32, fill: Rgb) -> bool {
    Tty::vt(n).is_some_and(|mut tty| paint(&mut tty, &blank_bytes(fill, ConsoleKind::host()), false))
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A console that records what it was sent.
    #[derive(Default)]
    struct Fake {
        vt: bool,
        bytes: Vec<u8>,
        graphics: std::cell::Cell<bool>,
    }

    impl Write for Fake {
        fn write(&mut self, buf: &[u8]) -> std::io::Result<usize> {
            self.bytes.extend_from_slice(buf);
            Ok(buf.len())
        }

        fn flush(&mut self) -> std::io::Result<()> {
            Ok(())
        }
    }

    impl Console for Fake {
        fn is_console_vt(&self) -> bool {
            self.vt
        }

        fn enter_graphics(&self) {
            self.graphics.set(true);
        }
    }

    #[test]
    fn linux_blank_paints_the_fill_colour_without_a_cursor() {
        let fill = Rgb { r: 0x1b, g: 0x2a, b: 0xf0 };
        assert_eq!(blank_bytes(fill, ConsoleKind::Linux), b"\x1b[0m\x1b[H\x1b[2J\x1b[3J\x1b[?25l\x1b]P01b2af0\x1b[H\x1b[2J".to_vec());
        assert_eq!(blank_bytes(Rgb::BLACK, ConsoleKind::Linux), b"\x1b[0m\x1b[H\x1b[2J\x1b[3J\x1b[?25l\x1b]P0000000\x1b[H\x1b[2J".to_vec());
        assert_eq!(blank_bytes(Rgb { r: 255, g: 255, b: 255 }, ConsoleKind::Linux), b"\x1b[0m\x1b[H\x1b[2J\x1b[3J\x1b[?25l\x1b]P0ffffff\x1b[H\x1b[2J".to_vec());
    }

    #[test]
    fn freebsd_blank_only_clears_and_hides_the_cursor() {
        let fill = Rgb { r: 0x1b, g: 0x2a, b: 0xf0 };
        assert_eq!(blank_bytes(fill, ConsoleKind::FreeBsd), b"\x1b[0m\x1b[H\x1b[2J\x1b[3J\x1b[?25l".to_vec());
    }

    #[test]
    fn text_sessions_get_the_palette_and_cursor_back() {
        assert_eq!(text_bytes(ConsoleKind::Linux), b"\x1b]R\x1b[0m\x1b[H\x1b[2J\x1b[?25h");
        assert_eq!(text_bytes(ConsoleKind::FreeBsd), b"\x1b[0m\x1b[H\x1b[2J\x1b[?25h");
    }

    #[test]
    fn only_a_console_vt_is_painted() {
        let mut pty = Fake::default();
        assert!(!paint(&mut pty, b"x", true));
        assert!(pty.bytes.is_empty() && !pty.graphics.get());
        let mut vt = Fake { vt: true, ..Fake::default() };
        assert!(paint(&mut vt, b"abc", false));
        assert_eq!(vt.bytes, b"abc");
        assert!(!vt.graphics.get());
        let mut vt = Fake { vt: true, ..Fake::default() };
        assert!(paint(&mut vt, b"abc", true));
        assert!(vt.graphics.get());
    }

    #[test]
    fn vt_paths_count_from_one() {
        assert_eq!(vt_path(0), None);
        if cfg!(target_os = "freebsd") {
            assert_eq!(vt_path(1).as_deref(), Some("/dev/ttyv0"));
            assert_eq!(vt_path(11).as_deref(), Some("/dev/ttyva"));
        } else {
            assert_eq!(vt_path(1).as_deref(), Some("/dev/tty1"));
            assert_eq!(vt_path(7).as_deref(), Some("/dev/tty7"));
        }
    }

    #[test]
    fn the_fill_is_black_until_a_source_is_registered() {
        // Nothing in this crate registers a source: the services crate
        // alone never reads the login screen's config.
        assert_eq!(fill(), Rgb::BLACK);
    }

    #[cfg(target_os = "freebsd")]
    #[test]
    fn freebsd_kd_request_encodings_match_consio() {
        // _IOR('K', 9, int) and _IOWINT('K', 10) from sys/consio.h / ioccom.h.
        assert_eq!(KDGETMODE, 0x4004_4B09);
        assert_eq!(KDSETMODE, 0x2004_4B0A);
    }
}
