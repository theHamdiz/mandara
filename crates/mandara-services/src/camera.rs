//! Pictures from a camera (V4L2): which cameras there are, and a capture
//! loop that hands each picture to its caller until it is told to stop.
//!
//! The kernel fills [`BUFFERS`] mapped buffers, the caller looks at one at a
//! time where it lies, and nothing is kept between pictures. A camera is
//! open only inside [`run`]: when that returns, its light is off.
//!
//! Blocking: call [`run`] and [`list`] from a thread of their own. Cameras
//! only libcamera can drive (some recent laptops' raw sensors) aren't listed.

use std::borrow::Cow;
use std::fs::{File, OpenOptions};
use std::io;
use std::os::fd::{AsRawFd as _, RawFd};
use std::os::unix::fs::OpenOptionsExt as _;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::{Duration, Instant};

/// A camera, as [`run`] opens it.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Camera {
    /// The device's name under `/dev` (`video0`).
    pub id: String,
    pub name: String,
}

/// How a picture's bytes lie.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Layout {
    /// Y U Y V: two pixels in four bytes.
    Yuyv,
    /// A plane of Y, then one of U V at half the size.
    Nv12,
    Rgb,
}

/// One picture, borrowed from the camera while the caller looks at it.
pub struct Picture<'a> {
    pub width: u32,
    pub height: u32,
    layout: Layout,
    /// Bytes from one row to the next.
    stride: usize,
    data: Cow<'a, [u8]>,
}

/// The size asked for; the camera gives its nearest.
const WANTED: (u32, u32) = (1280, 720);
/// Largest picture taken from a camera, either way.
const MAX_SIDE: u32 = 4096;
/// Slowest rate (pictures a second) a raw format may have before the
/// compressed one is taken instead.
const SMOOTH: u32 = 20;
const BUFFERS: u32 = 4;
const POLL_MS: i32 = 200;
/// A camera that gives no picture for this long isn't working.
const SILENT: Duration = Duration::from_secs(6);
/// Video devices looked at (`/dev/video0`…).
const MAX_DEVICES: u32 = 64;

// ── Pictures ─────────────────────────────────────────────────────────────

/// A full-range BT.601 colour, as webcams send.
fn rgb(y: u8, u: u8, v: u8) -> [u8; 3] {
    let (y, u, v) = (i32::from(y), i32::from(u) - 128, i32::from(v) - 128);
    let part = |c: i32| (y + ((c + 32768) >> 16)).clamp(0, 255) as u8;
    [part(91881 * v), part(-22554 * u - 46802 * v), part(116130 * u)]
}

impl Picture<'_> {
    /// Whether the bytes hold a whole picture (a driver can send less).
    fn whole(&self) -> bool {
        let (w, h) = (self.width as usize, self.height as usize);
        let (row, rows) = match self.layout {
            Layout::Yuyv => (w.div_ceil(2) * 4, h),
            Layout::Nv12 => (w.div_ceil(2) * 2, h + h.div_ceil(2)),
            Layout::Rgb => (w * 3, h),
        };
        w > 0 && h > 0 && self.stride >= row && self.data.len() >= self.stride * (rows - 1) + row
    }

    fn at(&self, x: usize, y: usize) -> [u8; 3] {
        let row = y * self.stride;
        match self.layout {
            Layout::Yuyv => {
                let pair = row + (x & !1) * 2;
                rgb(self.data[row + x * 2], self.data[pair + 1], self.data[pair + 3])
            }
            Layout::Nv12 => {
                let pair = (self.height as usize + y / 2) * self.stride + (x & !1);
                rgb(self.data[row + x], self.data[pair], self.data[pair + 1])
            }
            Layout::Rgb => [self.data[row + x * 3], self.data[row + x * 3 + 1], self.data[row + x * 3 + 2]],
        }
    }

    /// The picture at `w` × `h`, four bytes a pixel: red, green, blue, opaque.
    /// (Nearest pixels: it is for previews and for its own size.)
    pub fn rgba(&self, w: u32, h: u32) -> image::RgbaImage {
        let column: Vec<usize> = (0..w).map(|x| (u64::from(x) * u64::from(self.width) / u64::from(w.max(1))) as usize).collect();
        let mut out = Vec::with_capacity(w as usize * h as usize * 4);
        for y in 0..h {
            let from = (u64::from(y) * u64::from(self.height) / u64::from(h)) as usize;
            for &x in &column {
                let [r, g, b] = self.at(x, from);
                out.extend_from_slice(&[r, g, b, u8::MAX]);
            }
        }
        image::RgbaImage::from_raw(w, h, out).expect("four bytes for every pixel")
    }

    /// Its size when it fits into `w` × `h`, never enlarged.
    pub fn fitted(&self, w: u32, h: u32) -> (u32, u32) {
        let by = (f64::from(w) / f64::from(self.width)).min(f64::from(h) / f64::from(self.height)).min(1.0);
        let side = |of: u32| ((f64::from(of) * by).round() as u32).max(1);
        (side(self.width), side(self.height))
    }
}

/// A motion-JPEG picture, decoded.
fn jpeg(bytes: &[u8]) -> Option<Picture<'static>> {
    let mut reader = image::ImageReader::with_format(io::Cursor::new(bytes), image::ImageFormat::Jpeg);
    let mut limits = image::Limits::default();
    (limits.max_image_width, limits.max_image_height) = (Some(MAX_SIDE), Some(MAX_SIDE));
    reader.limits(limits);
    let picture = reader.decode().ok()?.into_rgb8();
    let (width, height) = picture.dimensions();
    Some(Picture { width, height, layout: Layout::Rgb, stride: width as usize * 3, data: Cow::Owned(picture.into_raw()) })
}

// ── The kernel's interface (linux/videodev2.h) ───────────────────────────

const CAP_CAPTURE: u32 = 0x1;
const CAP_STREAMING: u32 = 0x0400_0000;
const CAP_DEVICE: u32 = 0x8000_0000;
const TYPE_CAPTURE: u32 = 1;
const MEMORY_MMAP: u32 = 1;
const FIELD_ANY: u32 = 0;
const FLAG_ERROR: u32 = 0x40;
const INTERVAL_DISCRETE: u32 = 1;
const YUYV: u32 = u32::from_le_bytes(*b"YUYV");
const NV12: u32 = u32::from_le_bytes(*b"NV12");
const MJPG: u32 = u32::from_le_bytes(*b"MJPG");

#[repr(C)]
#[derive(Clone, Copy)]
struct Capability {
    driver: [u8; 16],
    card: [u8; 32],
    bus: [u8; 32],
    version: u32,
    capabilities: u32,
    device: u32,
    reserved: [u32; 3],
}

#[repr(C)]
#[derive(Clone, Copy)]
struct FormatName {
    index: u32,
    kind: u32,
    flags: u32,
    description: [u8; 32],
    pixels: u32,
    mbus: u32,
    reserved: [u32; 3],
}

#[repr(C)]
#[derive(Clone, Copy)]
struct Interval {
    index: u32,
    pixels: u32,
    width: u32,
    height: u32,
    kind: u32,
    /// Seconds (over, under) of the shortest; the rest is for ranges.
    time: [u32; 6],
    reserved: [u32; 2],
}

#[repr(C)]
#[derive(Clone, Copy)]
struct Pixels {
    width: u32,
    height: u32,
    pixels: u32,
    field: u32,
    stride: u32,
    size: u32,
    rest: [u32; 6],
}

/// The kernel's union of 200 bytes, which holds pointers.
#[repr(C)]
#[derive(Clone, Copy)]
union Shape {
    picture: Pixels,
    raw: [usize; 200 / size_of::<usize>()],
}

#[repr(C)]
#[derive(Clone, Copy)]
struct Format {
    kind: u32,
    shape: Shape,
}

#[repr(C)]
#[derive(Clone, Copy)]
struct Request {
    count: u32,
    kind: u32,
    memory: u32,
    capabilities: u32,
    flags: [u8; 4],
}

#[repr(C)]
#[derive(Clone, Copy)]
struct Buffer {
    index: u32,
    kind: u32,
    used: u32,
    flags: u32,
    field: u32,
    time: libc::timeval,
    timecode: [u32; 4],
    sequence: u32,
    memory: u32,
    /// Where it lies (`offset`), in a union with a pointer.
    offset: usize,
    length: u32,
    reserved: u32,
    request: u32,
}

/// A request's number, and what it is made of, as each system's libc has
/// them.
#[cfg(target_os = "linux")]
use libc::Ioctl;
#[cfg(target_os = "linux")]
const GROUP: u32 = b'V' as u32;
#[cfg(not(target_os = "linux"))]
type Ioctl = libc::c_ulong;
#[cfg(not(target_os = "linux"))]
const GROUP: libc::c_ulong = b'V' as libc::c_ulong;

const QUERYCAP: Ioctl = libc::_IOR::<Capability>(GROUP, 0);
const ENUM_FMT: Ioctl = libc::_IOWR::<FormatName>(GROUP, 2);
const S_FMT: Ioctl = libc::_IOWR::<Format>(GROUP, 5);
const REQBUFS: Ioctl = libc::_IOWR::<Request>(GROUP, 8);
const QUERYBUF: Ioctl = libc::_IOWR::<Buffer>(GROUP, 9);
const QBUF: Ioctl = libc::_IOWR::<Buffer>(GROUP, 15);
const DQBUF: Ioctl = libc::_IOWR::<Buffer>(GROUP, 17);
const STREAMON: Ioctl = libc::_IOW::<libc::c_int>(GROUP, 18);
const ENUM_INTERVALS: Ioctl = libc::_IOWR::<Interval>(GROUP, 75);

/// A request of the kernel's interface, and the structure it goes with.
///
/// # Safety
/// `T` must be the plain structure `request` was made for.
unsafe fn ask<T: Copy>(fd: RawFd, request: Ioctl, with: &mut T) -> io::Result<()> {
    loop {
        // SAFETY: the caller names the request's own structure, which is
        // borrowed for the whole call.
        if unsafe { libc::ioctl(fd, request, std::ptr::from_mut(with)) } >= 0 {
            return Ok(());
        }
        let error = io::Error::last_os_error();
        if error.kind() != io::ErrorKind::Interrupted {
            return Err(error);
        }
    }
}

/// A structure of plain numbers, all zero.
fn zeroed<T: Copy>() -> T {
    // SAFETY: used only for the integer structures above, for which zero is
    // a value.
    unsafe { std::mem::zeroed() }
}

/// A device that is open, which closes with it.
struct Device(File);

impl Device {
    fn open(id: &str) -> io::Result<Self> {
        if !is_id(id) {
            return Err(io::Error::new(io::ErrorKind::InvalidInput, "no such camera"));
        }
        OpenOptions::new().read(true).write(true).custom_flags(libc::O_NONBLOCK | libc::O_CLOEXEC).open(format!("/dev/{id}")).map(Self)
    }

    fn fd(&self) -> RawFd {
        self.0.as_raw_fd()
    }

    /// Its name, when it is a camera that can stream.
    fn camera(&self) -> Option<String> {
        let mut about: Capability = zeroed();
        // SAFETY: the request's own structure.
        unsafe { ask(self.fd(), QUERYCAP, &mut about) }.ok()?;
        let can = if about.capabilities & CAP_DEVICE != 0 { about.device } else { about.capabilities };
        (can & CAP_CAPTURE != 0 && can & CAP_STREAMING != 0 && !self.formats().is_empty()).then(|| name(&about.card))
    }

    /// The formats it has that can be read here.
    fn formats(&self) -> Vec<u32> {
        let mut found = Vec::new();
        for index in 0..32 {
            let mut format = FormatName { index, kind: TYPE_CAPTURE, ..zeroed() };
            // SAFETY: the request's own structure.
            if unsafe { ask(self.fd(), ENUM_FMT, &mut format) }.is_err() {
                break;
            }
            if [YUYV, NV12, MJPG].contains(&format.pixels) {
                found.push(format.pixels);
            }
        }
        found
    }

    /// Whether `pixels` comes fast enough at the wanted size.
    fn smooth(&self, pixels: u32) -> bool {
        let mut interval = Interval { pixels, width: WANTED.0, height: WANTED.1, ..zeroed() };
        // SAFETY: the request's own structure.
        unsafe { ask(self.fd(), ENUM_INTERVALS, &mut interval) }.is_ok() && (interval.kind != INTERVAL_DISCRETE || interval.time[0].saturating_mul(SMOOTH) <= interval.time[1])
    }

    fn set_format(&self, pixels: u32) -> io::Result<Pixels> {
        let mut format = Format { kind: TYPE_CAPTURE, shape: Shape { raw: [0; 200 / size_of::<usize>()] } };
        format.shape.picture = Pixels { width: WANTED.0, height: WANTED.1, pixels, field: FIELD_ANY, ..zeroed() };
        // SAFETY: the request's own structure.
        unsafe { ask(self.fd(), S_FMT, &mut format) }?;
        // SAFETY: the kernel filled the picture's part; any bits are numbers.
        let got = unsafe { format.shape.picture };
        if got.pixels != pixels || got.width == 0 || got.height == 0 || got.width > MAX_SIDE || got.height > MAX_SIDE {
            return Err(io::Error::new(io::ErrorKind::Unsupported, "the camera has no picture format that can be read"));
        }
        Ok(got)
    }

    fn buffer(index: u32) -> Buffer {
        Buffer { index, kind: TYPE_CAPTURE, memory: MEMORY_MMAP, ..zeroed() }
    }
}

/// A buffer the kernel fills, mapped here.
struct Mapped {
    at: *mut libc::c_void,
    length: usize,
}

impl Mapped {
    fn new(device: &Device, index: u32) -> io::Result<Self> {
        let mut buffer = Device::buffer(index);
        // SAFETY: the request's own structure.
        unsafe { ask(device.fd(), QUERYBUF, &mut buffer) }?;
        let length = buffer.length as usize;
        // The union's 32-bit offset, whatever the pointer's other bytes hold.
        let offset = (buffer.offset as u64 & u64::from(u32::MAX)) as libc::off_t;
        // SAFETY: a new mapping of the device's own buffer, checked below.
        let at = unsafe { libc::mmap(std::ptr::null_mut(), length, libc::PROT_READ | libc::PROT_WRITE, libc::MAP_SHARED, device.fd(), offset) };
        if at == libc::MAP_FAILED { Err(io::Error::last_os_error()) } else { Ok(Self { at, length }) }
    }

    /// Its first `used` bytes. Only while the kernel isn't filling it.
    fn bytes(&self, used: usize) -> &[u8] {
        // SAFETY: `length` bytes are mapped here until `self` is dropped.
        unsafe { std::slice::from_raw_parts(self.at.cast::<u8>(), used.min(self.length)) }
    }
}

impl Drop for Mapped {
    fn drop(&mut self) {
        // SAFETY: the mapping made in `new`, unmapped once.
        unsafe { libc::munmap(self.at, self.length) };
    }
}

fn is_id(id: &str) -> bool {
    id.strip_prefix("video").is_some_and(|n| !n.is_empty() && n.len() <= 3 && n.bytes().all(|b| b.is_ascii_digit()))
}

/// `HD Webcam: HD Webcam` is what many call themselves.
fn name(card: &[u8]) -> String {
    let end = card.iter().position(|b| *b == 0).unwrap_or(card.len());
    let full = String::from_utf8_lossy(&card[..end]);
    match full.split_once(':') {
        Some((first, rest)) if first.trim().starts_with(rest.trim()) || rest.trim().starts_with(first.trim()) => first.trim().to_string(),
        _ => full.trim().to_string(),
    }
}

/// Debug builds only: the picture file a made-up camera shows, for the
/// sandbox, which has no camera (and must not open a real one).
#[cfg(debug_assertions)]
fn stand_in() -> Option<std::path::PathBuf> {
    std::env::var_os("MANDARA_DEMO_CAMERA").map(Into::into)
}

/// A stand-in's pictures come 30 times a second.
#[cfg(debug_assertions)]
const STAND_IN_FRAME: Duration = Duration::from_millis(33);

/// Shows `file` until it is stopped.
#[cfg(debug_assertions)]
fn run_stand_in(file: &std::path::Path, stop: &AtomicBool, due: impl Fn() -> bool, mut each: impl FnMut(&Picture<'_>) -> bool) -> Result<(), String> {
    let picture = image::open(file).map_err(|e| e.to_string())?.into_rgb8();
    let (width, height) = picture.dimensions();
    let picture = Picture { width, height, layout: Layout::Rgb, stride: width as usize * 3, data: Cow::Borrowed(picture.as_raw()) };
    let mut first = true;
    while !stop.load(Ordering::Acquire) {
        if (std::mem::take(&mut first) || due()) && !each(&picture) {
            break;
        }
        std::thread::sleep(STAND_IN_FRAME);
    }
    Ok(())
}

/// The cameras that can be opened now.
pub fn list() -> Vec<Camera> {
    #[cfg(debug_assertions)]
    if stand_in().is_some() {
        return vec![Camera { id: "demo".into(), name: "Demo camera".into() }];
    }
    (0..MAX_DEVICES)
        .map(|n| format!("video{n}"))
        .filter(|id| std::path::Path::new("/dev").join(id).exists())
        .filter_map(|id| Device::open(&id).ok()?.camera().map(|name| Camera { id, name }))
        .collect()
}

/// Opens camera `id` and hands its pictures to `each`, until `stop` is set or
/// `each` returns `false`. One that isn't `due` is let go before it is
/// decoded. Returns why when it can't go on.
pub fn run(id: &str, stop: &AtomicBool, due: impl Fn() -> bool, mut each: impl FnMut(&Picture<'_>) -> bool) -> Result<(), String> {
    #[cfg(debug_assertions)]
    if let Some(file) = stand_in() {
        return run_stand_in(&file, stop, due, each);
    }
    let device = Device::open(id).map_err(why)?;
    let formats = device.formats();
    let raw = [YUYV, NV12].into_iter().filter(|f| formats.contains(f));
    let chosen = raw.clone().find(|f| device.smooth(*f)).or_else(|| formats.contains(&MJPG).then_some(MJPG)).or_else(|| raw.clone().next()).ok_or("the camera has no picture format that can be read")?;
    let format = device.set_format(chosen).map_err(why)?;
    let mut request = Request { count: BUFFERS, kind: TYPE_CAPTURE, memory: MEMORY_MMAP, ..zeroed() };
    // SAFETY: the request's own structure.
    unsafe { ask(device.fd(), REQBUFS, &mut request) }.map_err(why)?;
    // Dropped before the device, which ends the stream as it closes.
    let buffers = (0..request.count).map(|i| Mapped::new(&device, i)).collect::<io::Result<Vec<_>>>().map_err(why)?;
    for i in 0..request.count {
        // SAFETY: the request's own structure.
        unsafe { ask(device.fd(), QBUF, &mut Device::buffer(i)) }.map_err(why)?;
    }
    let mut kind = TYPE_CAPTURE as libc::c_int;
    // SAFETY: the request's own number.
    unsafe { ask(device.fd(), STREAMON, &mut kind) }.map_err(why)?;
    // The first picture is always handed over: it says that it works.
    let (mut last, mut seen) = (Instant::now(), false);
    while !stop.load(Ordering::Acquire) {
        let mut ready = libc::pollfd { fd: device.fd(), events: libc::POLLIN, revents: 0 };
        // SAFETY: one descriptor, borrowed for the call.
        if unsafe { libc::poll(&raw mut ready, 1, POLL_MS) } <= 0 {
            if last.elapsed() > SILENT {
                return Err("the camera gives no picture".into());
            }
            continue;
        }
        let mut buffer = Device::buffer(0);
        // SAFETY: the request's own structure.
        match unsafe { ask(device.fd(), DQBUF, &mut buffer) } {
            Err(e) if e.kind() == io::ErrorKind::WouldBlock => continue,
            Err(e) => return Err(why(e)),
            Ok(()) => {}
        }
        let Some(mapped) = buffers.get(buffer.index as usize) else { return Err("the camera's driver misbehaves".into()) };
        let mut go_on = true;
        let whole = buffer.flags & FLAG_ERROR == 0;
        if whole && !due() && seen {
            last = Instant::now();
        } else if whole {
            let bytes = mapped.bytes(buffer.used as usize);
            let layout = if format.pixels == NV12 { Layout::Nv12 } else { Layout::Yuyv };
            let picture = if format.pixels == MJPG { jpeg(bytes) } else { Some(Picture { width: format.width, height: format.height, layout, stride: format.stride as usize, data: Cow::Borrowed(bytes) }) };
            if let Some(picture) = picture.filter(Picture::whole) {
                last = Instant::now();
                seen = true;
                go_on = each(&picture);
            }
        }
        if !go_on {
            break;
        }
        if last.elapsed() > SILENT {
            return Err("the camera gives no picture".into());
        }
        // SAFETY: the request's own structure.
        unsafe { ask(device.fd(), QBUF, &mut buffer) }.map_err(why)?;
    }
    Ok(())
}

fn why(error: io::Error) -> String {
    match error.raw_os_error() {
        Some(libc::EBUSY) => "another app is using the camera".into(),
        Some(libc::ENODEV | libc::ENOENT | libc::ENXIO) => "the camera was unplugged".into(),
        Some(libc::EACCES | libc::EPERM) => "this user may not use the camera".into(),
        _ => error.to_string(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The sizes the kernel's own structures have on 64-bit systems: a wrong
    /// one makes another request.
    #[test]
    #[cfg(target_pointer_width = "64")]
    fn structures_are_as_big_as_the_kernels() {
        assert_eq!((size_of::<Capability>(), size_of::<FormatName>(), size_of::<Format>()), (104, 64, 208));
        assert_eq!((size_of::<Request>(), size_of::<Buffer>(), size_of::<Interval>()), (20, 88, 52));
        assert_eq!(size_of::<Pixels>(), 48);
        assert_eq!(std::mem::offset_of!(Buffer, offset), 64);
    }

    fn picture(width: u32, height: u32, layout: Layout, stride: usize, data: &[u8]) -> Picture<'_> {
        Picture { width, height, layout, stride, data: Cow::Borrowed(data) }
    }

    #[test]
    fn raw_pictures_become_colours() {
        // Two pixels: white and black, no colour.
        let gray = picture(2, 1, Layout::Yuyv, 4, &[255, 128, 0, 128]);
        assert!(gray.whole());
        assert_eq!(gray.rgba(2, 1).into_raw(), [255, 255, 255, 255, 0, 0, 0, 255]);
        // Red, in a picture of 2 × 2 with rows of 4 bytes.
        let red = picture(2, 2, Layout::Nv12, 4, &[76, 76, 0, 0, 76, 76, 0, 0, 84, 255, 0, 0]);
        assert!(red.whole());
        let [r, g, b, _] = red.rgba(1, 1).get_pixel(0, 0).0;
        assert!(r > 250 && g < 8 && b < 8, "{r} {g} {b}");
    }

    #[test]
    fn a_picture_cut_short_is_not_read() {
        assert!(!picture(4, 2, Layout::Yuyv, 8, &[0; 15]).whole());
        assert!(picture(4, 2, Layout::Yuyv, 8, &[0; 16]).whole());
        assert!(!picture(4, 2, Layout::Yuyv, 4, &[0; 64]).whole(), "rows closer than they are long");
        assert!(!picture(0, 0, Layout::Rgb, 0, &[]).whole());
        assert!(!picture(4, 4, Layout::Nv12, 4, &[0; 20]).whole() && picture(4, 4, Layout::Nv12, 4, &[0; 24]).whole());
    }

    #[test]
    fn a_compressed_picture_is_decoded_and_rubbish_is_not() {
        let mut bytes = io::Cursor::new(Vec::new());
        image::RgbImage::from_pixel(16, 8, image::Rgb([200, 40, 40])).write_to(&mut bytes, image::ImageFormat::Jpeg).unwrap();
        let picture = jpeg(bytes.get_ref()).unwrap();
        assert!((picture.width, picture.height) == (16, 8) && picture.whole());
        let [r, g, _, _] = picture.rgba(16, 8).get_pixel(3, 3).0;
        assert!(r.abs_diff(200) < 6 && g.abs_diff(40) < 6);
        assert!(jpeg(b"not a picture").is_none());
    }

    #[test]
    fn previews_keep_their_shape_and_are_never_enlarged() {
        let p = picture(1280, 720, Layout::Rgb, 3840, &[]);
        assert_eq!(p.fitted(640, 640), (640, 360));
        assert_eq!(p.fitted(4000, 4000), (1280, 720));
        assert_eq!(p.fitted(1, 1), (1, 1));
    }

    #[test]
    fn only_video_devices_are_opened() {
        assert!(is_id("video0") && is_id("video12"));
        for bad in ["", "video", "video0/../mem", "../video0", "null", "video1234", "videoa"] {
            assert!(!is_id(bad) && Device::open(bad).is_err(), "{bad}");
        }
        assert_eq!(name(b"HD Webcam: HD Webcam\0\0"), "HD Webcam");
        assert_eq!(name(b"Dock: Left\0"), "Dock: Left");
    }

    /// With a camera the kernel makes up (`modprobe vivid`), in a virtual
    /// machine: it is listed, gives pictures and lets go again.
    #[test]
    #[ignore = "needs a virtual camera"]
    fn a_virtual_camera_gives_pictures() {
        let cameras = list();
        assert!(!cameras.is_empty());
        for camera in &cameras {
            for _ in 0..2 {
                let (stop, mut seen) = (AtomicBool::new(false), 0);
                let mut different = std::collections::HashSet::new();
                run(&camera.id, &stop, || true, |p| {
                    seen += 1;
                    let (w, h) = p.fitted(320, 320);
                    different.insert(p.rgba(w, h).into_raw());
                    assert!(w == 320 && h < 320);
                    seen < 10
                })
                .unwrap_or_else(|e| panic!("{camera:?}: {e}"));
                assert!(seen == 10 && different.len() > 1, "{camera:?}: {seen} pictures, {} of them different", different.len());
            }
            println!("{camera:?} works");
        }
    }
}
