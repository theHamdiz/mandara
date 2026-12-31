//! A safe wrapper over `rav1d` (the Rust port of dav1d), built with dav1d's
//! assembly: it picks AVX-512, AVX2, SSE or NEON for the processor it runs on.
//!
//! rav1d exposes dav1d's C-shaped API as Rust functions; this module owns
//! the context and picture references and turns them into plain values.

use std::mem::MaybeUninit;
use std::ptr::NonNull;
use std::time::Duration;

use rav1d::include::dav1d::data::Dav1dData;
use rav1d::include::dav1d::dav1d::{
    DAV1D_INLOOPFILTER_ALL, DAV1D_INLOOPFILTER_DEBLOCK, Dav1dContext, Dav1dSettings,
};
use rav1d::include::dav1d::headers::{
    DAV1D_MC_BT470BG, DAV1D_MC_BT601, DAV1D_PIXEL_LAYOUT_I400, DAV1D_PIXEL_LAYOUT_I420,
    DAV1D_PIXEL_LAYOUT_I422,
};
use rav1d::include::dav1d::picture::Dav1dPicture;
use rav1d::src::lib::{
    dav1d_close, dav1d_data_create, dav1d_data_unref, dav1d_default_settings, dav1d_get_picture,
    dav1d_open, dav1d_picture_unref, dav1d_send_data,
};

use super::yuv::{Crop, Layout, Matrix, Sample, Target, YuvFrame, convert_region, to_bgra};

const EAGAIN: i32 = -libc::EAGAIN;

/// Upper bound for automatic (`threads: 0`) worker counts.
const MAX_THREADS: usize = 16;
/// dav1d's largest accepted `max_frame_delay`.
const MAX_FRAME_DELAY: u32 = 256;

/// Decoder tuning.
#[derive(Copy, Clone, Debug, Default)]
pub struct DecoderSettings {
    /// Worker threads (0 = one per core).
    pub threads: usize,
    /// Faster, slightly softer decoding for slow machines: CDEF and loop
    /// restoration off, no film-grain synthesis.
    pub lite: bool,
    /// Frames decoded in parallel (0 = automatic, from the thread count).
    /// Every frame in flight holds a picture, so a low value saves memory.
    pub frame_delay: u32,
}

pub struct Av1Decoder {
    ctx: Option<Dav1dContext>,
}

/// A decoded picture: rav1d's pool, or planes owned after another decoder
/// (ffmpeg, including VA-API) produced them.
pub struct Picture {
    inner: PictureInner,
    /// Display rotation still to apply. ffmpeg pictures are already upright.
    rotation: i32,
}

enum PictureInner {
    Av1(Dav1dPicture),
    Planes(OwnedPlanes),
}

/// 8-bit 4:2:0 planes from a decoder that is not rav1d.
struct OwnedPlanes {
    width: usize,
    height: usize,
    pts: Duration,
    y: Vec<u8>,
    u: Vec<u8>,
    v: Vec<u8>,
    matrix: Matrix,
}

/// Bytes of paired chroma split at a time.
const PAIRS: usize = 64 * 1024;

/// An 8-bit 4:2:0 picture arriving over a pipe, read straight into the
/// planes it will be shown from.
pub(crate) struct Planes {
    width: usize,
    height: usize,
    y: Vec<u8>,
    u: Vec<u8>,
    v: Vec<u8>,
    /// Bytes of the picture taken so far.
    at: usize,
    /// Chroma that arrives as `U V` pairs passes through here (empty: it
    /// arrives as planes), and how much of it waits for its other half.
    pairs: Vec<u8>,
    waiting: usize,
}

impl Planes {
    pub fn new(width: usize, height: usize, paired: bool) -> Self {
        let chroma = width.div_ceil(2) * height.div_ceil(2);
        Self {
            width,
            height,
            y: vec![0; width * height],
            u: vec![0; chroma],
            v: vec![0; chroma],
            at: 0,
            pairs: vec![0; if paired { PAIRS.min(chroma * 2) } else { 0 }],
            waiting: 0,
        }
    }

    fn len(&self) -> usize {
        self.y.len() + self.u.len() + self.v.len()
    }

    pub fn is_full(&self) -> bool {
        self.at == self.len()
    }

    /// Where the next bytes go: never empty before the picture is full.
    pub fn room(&mut self) -> &mut [u8] {
        let (y, c) = (self.y.len(), self.u.len());
        let left = self.len() - self.at;
        if self.at < y {
            &mut self.y[self.at..]
        } else if !self.pairs.is_empty() {
            let end = self.pairs.len().min(self.waiting + left);
            &mut self.pairs[self.waiting..end]
        } else if self.at < y + c {
            &mut self.u[self.at - y..]
        } else {
            &mut self.v[self.at - y - c..]
        }
    }

    /// `n` bytes were read into [`Self::room`].
    pub fn read(&mut self, n: usize) {
        let y = self.y.len();
        if self.at >= y && !self.pairs.is_empty() {
            let first = (self.at - y) / 2;
            let have = self.waiting + n;
            let (whole, half) = self.pairs[..have].as_chunks::<2>();
            for ((pair, u), v) in whole.iter().zip(&mut self.u[first..]).zip(&mut self.v[first..]) {
                (*u, *v) = (pair[0], pair[1]);
            }
            self.waiting = half.len();
            if let Some(&odd) = half.first() {
                self.pairs[0] = odd;
            }
        }
        self.at += n;
    }
}

impl Picture {
    /// A complete picture in `matrix`'s colours (limited range).
    pub(crate) fn from_planes(p: Planes, pts: Duration, matrix: Matrix) -> Option<Self> {
        if !p.is_full() || p.y.is_empty() {
            return None;
        }
        let Planes { width, height, y, u, v, .. } = p;
        Some(Self { inner: PictureInner::Planes(OwnedPlanes { width, height, pts, y, u, v, matrix }), rotation: 0 })
    }

    /// Builds a picture from packed yuv420p (`Y`, then `U`, then `V`).
    pub fn from_yuv420(
        width: usize,
        height: usize,
        pts: Duration,
        mut yuv: Vec<u8>,
    ) -> Option<Self> {
        if width == 0 || height == 0 {
            return None;
        }
        let y_len = width.checked_mul(height)?;
        let cw = width.div_ceil(2);
        let ch = height.div_ceil(2);
        let c_len = cw.checked_mul(ch)?;
        if yuv.len() != y_len + 2 * c_len {
            return None;
        }
        let v = yuv.split_off(y_len + c_len);
        let u = yuv.split_off(y_len);
        Some(Self {
            inner: PictureInner::Planes(OwnedPlanes {
                width,
                height,
                pts,
                y: yuv,
                u,
                v,
                matrix: Matrix::Bt709,
            }),
            rotation: 0,
        })
    }

    /// Marks a native picture with the container's display rotation.
    /// Quarter turns only; anything else stays unrotated.
    pub fn set_rotation(&mut self, rotation: i32) {
        self.rotation = match rotation.rem_euclid(360) {
            turn @ (90 | 180 | 270) => turn,
            _ => 0,
        };
    }
}

impl Av1Decoder {
    pub fn new(settings: DecoderSettings) -> Result<Self, String> {
        let mut s = MaybeUninit::<Dav1dSettings>::uninit();
        // SAFETY: `dav1d_default_settings` fully initializes the struct.
        let mut s = unsafe {
            dav1d_default_settings(NonNull::new_unchecked(s.as_mut_ptr()));
            s.assume_init()
        };
        let cores = std::thread::available_parallelism()
            .map(|n| n.get())
            .unwrap_or(4);
        s.n_threads = if settings.threads == 0 {
            cores.min(MAX_THREADS)
        } else {
            settings.threads
        } as i32;
        // 0 = automatic frame delay, so frames decode in parallel.
        s.max_frame_delay = settings.frame_delay.min(MAX_FRAME_DELAY) as i32;
        if settings.lite {
            s.inloop_filters = DAV1D_INLOOPFILTER_DEBLOCK;
            s.apply_grain = 0;
        } else {
            s.inloop_filters = DAV1D_INLOOPFILTER_ALL;
        }
        let mut ctx: Option<Dav1dContext> = None;
        // SAFETY: both pointers are valid for the call's duration.
        let res = unsafe { dav1d_open(Some(NonNull::from(&mut ctx)), Some(NonNull::from(&mut s))) };
        if res.0 != 0 || ctx.is_none() {
            return Err(format!("AV1 decoder failed to start (error {})", res.0));
        }
        Ok(Self { ctx })
    }

    /// Feeds one temporal unit and returns every picture that became ready.
    pub fn decode(&mut self, packet: &[u8], pts: Duration) -> Result<Vec<Picture>, String> {
        let mut out = Vec::new();
        if packet.is_empty() {
            return Ok(out);
        }
        let mut data = Dav1dData::default();
        // SAFETY: `data` is a valid, writable Dav1dData; the returned buffer
        // has `packet.len()` writable bytes.
        unsafe {
            let buf = dav1d_data_create(Some(NonNull::from(&mut data)), packet.len());
            if buf.is_null() {
                return Err("out of memory".into());
            }
            std::ptr::copy_nonoverlapping(packet.as_ptr(), buf, packet.len());
        }
        data.m.timestamp = pts.as_nanos() as i64;
        let mut guard = 0;
        while data.sz > 0 {
            // SAFETY: ctx is open; data was created by dav1d_data_create.
            let res = unsafe { dav1d_send_data(self.ctx, Some(NonNull::from(&mut data))) };
            if res.0 != 0 && res.0 != EAGAIN {
                // SAFETY: releases what's left of our data reference.
                unsafe { dav1d_data_unref(Some(NonNull::from(&mut data))) };
                return Err(format!("AV1 decode error {}", res.0));
            }
            match self.picture()? {
                Some(p) => out.push(p),
                None if res.0 == EAGAIN => {
                    guard += 1;
                    if guard > 1000 {
                        // SAFETY: as above.
                        unsafe { dav1d_data_unref(Some(NonNull::from(&mut data))) };
                        return Err("AV1 decoder stalled".into());
                    }
                }
                None => {}
            }
        }
        while let Some(p) = self.picture()? {
            out.push(p);
        }
        Ok(out)
    }

    /// Pictures still inside the decoder at end of stream.
    pub fn drain(&mut self) -> Result<Vec<Picture>, String> {
        let mut out = Vec::new();
        for _ in 0..256 {
            match self.picture()? {
                Some(p) => out.push(p),
                None => break,
            }
        }
        Ok(out)
    }

    fn picture(&mut self) -> Result<Option<Picture>, String> {
        let mut pic = Dav1dPicture::default();
        // SAFETY: ctx is open; pic is valid to write.
        let res = unsafe { dav1d_get_picture(self.ctx, Some(NonNull::from(&mut pic))) };
        match res.0 {
            0 => Ok(Some(Picture {
                inner: PictureInner::Av1(pic),
                rotation: 0,
            })),
            EAGAIN => Ok(None),
            e => Err(format!("AV1 decode error {e}")),
        }
    }
}

impl Drop for Av1Decoder {
    fn drop(&mut self) {
        if self.ctx.is_some() {
            // SAFETY: ctx came from dav1d_open and is closed exactly once.
            unsafe { dav1d_close(Some(NonNull::from(&mut self.ctx))) };
        }
    }
}

// SAFETY: a picture is a reference-counted handle into rav1d's picture pool
// (atomic `Arc`s inside); dav1d's API allows pictures to be read and
// released on any thread, independently of the decoder context.
unsafe impl Send for Picture {}

// SAFETY: every `&self` method only reads the decoded planes and headers,
// which rav1d never mutates once a picture is output; shared readers on
// several threads (one per output converting the same frame) are fine.
unsafe impl Sync for Picture {}

impl Drop for Picture {
    fn drop(&mut self) {
        if let PictureInner::Av1(pic) = &mut self.inner {
            // SAFETY: pic was filled by dav1d_get_picture and is released once.
            unsafe { dav1d_picture_unref(Some(NonNull::from(pic))) };
        }
    }
}

impl Picture {
    fn av1(&self) -> Option<&Dav1dPicture> {
        match &self.inner {
            PictureInner::Av1(pic) => Some(pic),
            PictureInner::Planes(_) => None,
        }
    }

    fn coded_width(&self) -> usize {
        match &self.inner {
            PictureInner::Av1(pic) => pic.p.w.max(0) as usize,
            PictureInner::Planes(p) => p.width,
        }
    }

    fn coded_height(&self) -> usize {
        match &self.inner {
            PictureInner::Av1(pic) => pic.p.h.max(0) as usize,
            PictureInner::Planes(p) => p.height,
        }
    }

    pub fn width(&self) -> usize {
        let (width, _) = crate::display_size(self.coded_width() as u32, self.coded_height() as u32, self.rotation);
        width as usize
    }

    pub fn height(&self) -> usize {
        let (_, height) = crate::display_size(self.coded_width() as u32, self.coded_height() as u32, self.rotation);
        height as usize
    }

    pub fn pts(&self) -> Duration {
        match &self.inner {
            PictureInner::Av1(pic) => Duration::from_nanos(pic.m.timestamp.max(0) as u64),
            PictureInner::Planes(p) => p.pts,
        }
    }

    pub fn bits(&self) -> u32 {
        self.av1().map_or(8, |pic| pic.p.bpc.max(8) as u32)
    }

    fn layout(&self) -> Layout {
        let Some(pic) = self.av1() else {
            return Layout::I420;
        };
        match pic.p.layout {
            DAV1D_PIXEL_LAYOUT_I400 => Layout::I400,
            DAV1D_PIXEL_LAYOUT_I420 => Layout::I420,
            DAV1D_PIXEL_LAYOUT_I422 => Layout::I422,
            _ => Layout::I444,
        }
    }

    /// (matrix, full range) from the sequence header; BT.709 limited when
    /// unspecified (what encoders assume for HD content).
    fn color(&self) -> (Matrix, bool) {
        let Some(pic) = self.av1() else {
            return (Matrix::Bt709, false);
        };
        let Some(seq) = pic.seq_hdr else {
            return (Matrix::Bt709, false);
        };
        // SAFETY: the sequence header lives as long as the picture reference.
        let seq = unsafe { seq.as_ref() };
        let matrix = match seq.mtrx {
            DAV1D_MC_BT470BG | DAV1D_MC_BT601 => Matrix::Bt601,
            9 | 10 => Matrix::Bt2020,
            _ => Matrix::Bt709,
        };
        (matrix, seq.color_range != 0)
    }

    /// Hands the picture's planes (8-bit or high bit depth) to `visit`;
    /// `None` for an empty picture.
    fn planes<V: Visit>(&self, visit: V) -> Option<V::Out> {
        let (w, h) = (self.coded_width(), self.coded_height());
        if w == 0 || h == 0 {
            return None;
        }
        if let PictureInner::Planes(p) = &self.inner {
            let cw = w.div_ceil(2);
            return Some(visit.frame(&YuvFrame {
                width: w,
                height: h,
                layout: Layout::I420,
                y: p.y.as_slice(),
                u: p.u.as_slice(),
                v: p.v.as_slice(),
                y_stride: w,
                uv_stride: cw,
                bits: 8,
                full_range: false,
                matrix: p.matrix,
            }));
        }
        let pic = self.av1()?;
        let layout = self.layout();
        let (matrix, full_range) = self.color();
        let ch = match layout {
            Layout::I420 => h.div_ceil(2),
            _ => h,
        };
        let (ys, cs) = (pic.stride[0].max(0) as usize, pic.stride[1].max(0) as usize);
        let plane = |i: usize, bytes: usize| -> Option<NonNull<u8>> {
            if bytes == 0 {
                None
            } else {
                pic.data[i].map(|p| p.cast::<u8>())
            }
        };
        let y_bytes = ys * h;
        let c_bytes = if layout == Layout::I400 { 0 } else { cs * ch };
        let y = plane(0, y_bytes)?;
        let (u, v) = (plane(1, c_bytes), plane(2, c_bytes));
        if self.bits() > 8 {
            // SAFETY: dav1d guarantees `stride * rows` bytes per plane,
            // 2-byte aligned for high bit depth, alive as long as `self`.
            let (yp, up, vp) = unsafe {
                (
                    std::slice::from_raw_parts(y.as_ptr() as *const u16, y_bytes / 2),
                    u.map_or(&[][..], |p| {
                        std::slice::from_raw_parts(p.as_ptr() as *const u16, c_bytes / 2)
                    }),
                    v.map_or(&[][..], |p| {
                        std::slice::from_raw_parts(p.as_ptr() as *const u16, c_bytes / 2)
                    }),
                )
            };
            Some(visit.frame(&YuvFrame {
                width: w,
                height: h,
                layout,
                y: yp,
                u: up,
                v: vp,
                y_stride: ys / 2,
                uv_stride: cs / 2,
                bits: self.bits(),
                full_range,
                matrix,
            }))
        } else {
            // SAFETY: as above, for 8-bit planes.
            let (yp, up, vp) = unsafe {
                (
                    std::slice::from_raw_parts(y.as_ptr() as *const u8, y_bytes),
                    u.map_or(&[][..], |p| {
                        std::slice::from_raw_parts(p.as_ptr() as *const u8, c_bytes)
                    }),
                    v.map_or(&[][..], |p| {
                        std::slice::from_raw_parts(p.as_ptr() as *const u8, c_bytes)
                    }),
                )
            };
            Some(visit.frame(&YuvFrame {
                width: w,
                height: h,
                layout,
                y: yp,
                u: up,
                v: vp,
                y_stride: ys,
                uv_stride: cs,
                bits: 8,
                full_range,
                matrix,
            }))
        }
    }

    /// Converts to BGRA (optionally at half resolution).
    pub fn to_bgra(&self, half: bool) -> Option<(Vec<u8>, usize, usize)> {
        if self.rotation == 0 {
            return self.planes(ToBgra(half));
        }
        let (width, height) = (self.width(), self.height());
        if width == 0 || height == 0 {
            return None;
        }
        let (ow, oh) = super::yuv::output_size(width, height, half);
        let mut out = vec![0u8; ow.checked_mul(oh)?.checked_mul(4)?];
        let mut dst = Target {
            data: &mut out,
            width: ow as u32,
            height: oh as u32,
            stride: ow * 4,
            order: super::yuv::PixelOrder::Bgra,
        };
        let crop = Crop {
            x: 0,
            y: 0,
            w: width as u32,
            h: height as u32,
        };
        if !self.convert_region(crop, &mut dst, 1) {
            return None;
        }
        Some((out, ow, oh))
    }

    /// Converts the source rectangle `crop` straight into `dst` (scaled to
    /// its size: 1:1, an exact 2× box filter, or nearest sampling) using up
    /// to `threads` threads. `crop` is in display pixels, after rotation.
    /// `false` for an empty picture.
    pub fn convert_region(&self, crop: Crop, dst: &mut Target<'_>, threads: usize) -> bool {
        if self.rotation == 0 {
            return self.planes(Region { crop, dst, threads }).is_some();
        }
        self.planes(Turned {
            rotation: self.rotation,
            crop,
            dst,
            threads,
        })
        .is_some()
    }

    /// The whole picture as a straight-alpha RGBA image (opaque).
    pub fn to_rgba_image(&self) -> Option<image::RgbaImage> {
        let (w, h) = (self.width() as u32, self.height() as u32);
        let mut data = vec![0u8; w as usize * h as usize * 4];
        let mut dst = Target {
            data: &mut data,
            width: w,
            height: h,
            stride: w as usize * 4,
            order: super::yuv::PixelOrder::Rgba,
        };
        if !self.convert_region(Crop { x: 0, y: 0, w, h }, &mut dst, 1) {
            return None;
        }
        image::RgbaImage::from_raw(w, h, data)
    }
}

/// Something done with a picture's planes, at either sample depth.
trait Visit {
    type Out;
    fn frame<S: Sample>(self, f: &YuvFrame<'_, S>) -> Self::Out;
}

/// Whole-frame BGRA conversion (optionally at half resolution).
struct ToBgra(bool);

impl Visit for ToBgra {
    type Out = (Vec<u8>, usize, usize);
    fn frame<S: Sample>(self, f: &YuvFrame<'_, S>) -> Self::Out {
        to_bgra(f, self.0)
    }
}

/// Region conversion into a caller's buffer.
struct Region<'a, 'b> {
    crop: Crop,
    dst: &'a mut Target<'b>,
    threads: usize,
}

impl Visit for Region<'_, '_> {
    type Out = ();
    fn frame<S: Sample>(self, f: &YuvFrame<'_, S>) {
        convert_region(f, self.crop, self.dst, self.threads);
    }
}

/// Region conversion of a picture that still needs its display rotation.
struct Turned<'a, 'b> {
    rotation: i32,
    crop: Crop,
    dst: &'a mut Target<'b>,
    threads: usize,
}

impl Visit for Turned<'_, '_> {
    type Out = ();
    fn frame<S: Sample>(self, f: &YuvFrame<'_, S>) {
        convert_turned(f, self.rotation, self.crop, self.dst, self.threads);
    }
}

/// The coded rectangle a display crop came from. Quarter turns map
/// rectangles to rectangles.
fn coded_crop(crop: Crop, coded_w: u32, coded_h: u32, rotation: i32) -> Crop {
    match rotation {
        90 => Crop {
            x: coded_w.saturating_sub(crop.y.saturating_add(crop.h)),
            y: crop.x,
            w: crop.h,
            h: crop.w,
        },
        270 => Crop {
            x: crop.y,
            y: coded_h.saturating_sub(crop.x.saturating_add(crop.w)),
            w: crop.h,
            h: crop.w,
        },
        180 => Crop {
            x: coded_w.saturating_sub(crop.x.saturating_add(crop.w)),
            y: coded_h.saturating_sub(crop.y.saturating_add(crop.h)),
            w: crop.w,
            h: crop.h,
        },
        _ => crop,
    }
}

/// Rotates a tightly packed `sw × sh` picture into display orientation.
/// `+90` is counterclockwise, matching ffmpeg's autorotate.
fn rotate_packed(src: &[u8], sw: u32, sh: u32, rotation: i32, dst: &mut [u8]) {
    let (sw, sh) = (sw as usize, sh as usize);
    let (dw, dh) = match rotation {
        90 | 270 => (sh, sw),
        _ => (sw, sh),
    };
    if src.len() < sw * sh * 4 || dst.len() < dw * dh * 4 {
        return;
    }
    for y in 0..sh {
        for x in 0..sw {
            let (nx, ny) = match rotation {
                90 => (y, sw - 1 - x),
                270 => (sh - 1 - y, x),
                180 => (sw - 1 - x, sh - 1 - y),
                _ => (x, y),
            };
            let si = (y * sw + x) * 4;
            let di = (ny * dw + nx) * 4;
            dst[di..di + 4].copy_from_slice(&src[si..si + 4]);
        }
    }
}

/// Scales a packed display crop into `dst`, the same sampling
/// [`convert_region`] uses for an unrotated crop.
fn scale_packed(src: &[u8], sw: u32, sh: u32, dst: &mut Target<'_>) {
    let (dw, dh) = (dst.width as usize, dst.height as usize);
    if dw == 0 || dh == 0 || sw == 0 || sh == 0 || dst.stride < dw * 4 {
        return;
    }
    let mode = super::yuv::sampling(
        Crop {
            x: 0,
            y: 0,
            w: sw,
            h: sh,
        },
        dst.width,
        dst.height,
    );
    for y in 0..dh {
        let row = y * dst.stride;
        for x in 0..dw {
            let di = row + x * 4;
            if di + 4 > dst.data.len() {
                return;
            }
            match mode {
                super::yuv::Sampling::Direct => {
                    let si = (y * sw as usize + x) * 4;
                    dst.data[di..di + 4].copy_from_slice(&src[si..si + 4]);
                }
                super::yuv::Sampling::Half => {
                    let sx = x * 2;
                    let sy = y * 2;
                    for c in 0..4 {
                        let mut sum = 0u16;
                        for oy in 0..2 {
                            for ox in 0..2 {
                                let si = ((sy + oy) * sw as usize + sx + ox) * 4 + c;
                                sum += u16::from(src[si]);
                            }
                        }
                        dst.data[di + c] = ((sum + 2) / 4) as u8;
                    }
                }
                super::yuv::Sampling::Nearest => {
                    let sx = (((x as u32 * 2 + 1) * sw) / (dw as u32 * 2)).min(sw - 1) as usize;
                    let sy = (((y as u32 * 2 + 1) * sh) / (dh as u32 * 2)).min(sh - 1) as usize;
                    let si = (sy * sw as usize + sx) * 4;
                    dst.data[di..di + 4].copy_from_slice(&src[si..si + 4]);
                }
            }
        }
    }
}

fn convert_turned<S: super::yuv::Sample>(
    frame: &YuvFrame<'_, S>,
    rotation: i32,
    crop: Crop,
    dst: &mut Target<'_>,
    threads: usize,
) {
    let (display_w, display_h) = crate::display_size(frame.width as u32, frame.height as u32, rotation);
    let crop = crop.clamp_to(display_w, display_h);
    let coded = coded_crop(crop, frame.width as u32, frame.height as u32, rotation).clamp_to(frame.width as u32, frame.height as u32);
    let mut coded_px = vec![0u8; coded.w as usize * coded.h as usize * 4];
    let mut coded_dst = Target {
        data: &mut coded_px,
        width: coded.w,
        height: coded.h,
        stride: coded.w as usize * 4,
        order: dst.order,
    };
    convert_region(frame, coded, &mut coded_dst, threads);
    let (up_w, up_h) = crate::display_size(coded.w, coded.h, rotation);
    let mut upright = vec![0u8; up_w as usize * up_h as usize * 4];
    rotate_packed(&coded_px, coded.w, coded.h, rotation, &mut upright);
    scale_packed(&upright, up_w, up_h, dst);
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A picture reads the same however its bytes are cut on the way.
    #[test]
    fn paired_chroma_is_split_across_any_reads() {
        let (w, h) = (6, 4);
        let planar: Vec<u8> = (0..w * h * 3 / 2).map(|i| i as u8).collect();
        let (y, chroma) = planar.split_at(w * h);
        let (u, v) = chroma.split_at(chroma.len() / 2);
        let paired: Vec<u8> = y.iter().copied().chain(u.iter().zip(v).flat_map(|(u, v)| [*u, *v])).collect();
        for (bytes, pairs) in [(&planar, false), (&paired, true)] {
            for step in [1, 3, 5, 100] {
                let (mut p, mut rest) = (Planes::new(w, h, pairs), &bytes[..]);
                while !p.is_full() {
                    let room = p.room();
                    let n = room.len().min(step);
                    room[..n].copy_from_slice(&rest[..n]);
                    rest = &rest[n..];
                    p.read(n);
                }
                assert!(rest.is_empty() && p.y == y && p.u == u && p.v == v, "{pairs} {step}");
            }
        }
        assert!(Picture::from_planes(Planes::new(w, h, true), Duration::ZERO, Matrix::Bt709).is_none(), "not all of it came");
    }
}
