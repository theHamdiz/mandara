//! Hardware video decode: VA-API profiles the GPU can actually run.
//!
//! Older GPUs (Polaris and anything before ~2021) decode H.264 in hardware
//! and leave AV1 to the CPU. The probe asks libva for the profiles on each
//! DRM render node, then `vainfo` if libva is missing, and only then asks
//! ffmpeg whether VA-API exists at all (H.264 only — never AV1) so Auto
//! never converts a modern GPU's AV1 just because `vainfo` is not installed.

use std::ffi::{c_int, c_void};
use std::os::unix::io::AsRawFd;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::OnceLock;

/// Codecs a wallpaper can play or convert to.
#[derive(Copy, Clone, Debug, PartialEq, Eq, Hash)]
pub enum Codec {
    Av1,
    Vp9,
    H264,
}

impl Codec {
    pub const ALL: [Self; 3] = [Self::H264, Self::Vp9, Self::Av1];

    pub fn id(self) -> &'static str {
        match self {
            Self::Av1 => "av1",
            Self::Vp9 => "vp9",
            Self::H264 => "h264",
        }
    }

    pub fn parse(name: &str) -> Option<Self> {
        match name.trim().to_ascii_lowercase().as_str() {
            "av1" | "av01" => Some(Self::Av1),
            "vp9" | "vp09" => Some(Self::Vp9),
            "h264" | "avc" | "avc1" => Some(Self::H264),
            _ => None,
        }
    }

    /// vainfo / ffmpeg profile needles that mean this codec decodes.
    fn vainfo_needles(self) -> &'static [&'static str] {
        match self {
            Self::Av1 => &["VAProfileAV1"],
            Self::Vp9 => &["VAProfileVP9"],
            Self::H264 => &["VAProfileH264"],
        }
    }
}

/// What this machine can hardware-decode.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Vaapi {
    pub device: Option<PathBuf>,
    pub av1: bool,
    pub vp9: bool,
    pub h264: bool,
}

impl Vaapi {
    pub fn supports(&self, codec: Codec) -> bool {
        match codec {
            Codec::Av1 => self.av1,
            Codec::Vp9 => self.vp9,
            Codec::H264 => self.h264,
        }
    }

    pub fn any(&self) -> bool {
        self.av1 || self.vp9 || self.h264
    }

    /// Best hardware codec for Auto: keep `source` when the GPU decodes it,
    /// otherwise the lightest codec it does decode.
    pub fn auto_target(&self, source: Option<Codec>) -> Option<Codec> {
        if let Some(c) = source
            && self.supports(c)
        {
            return Some(c);
        }
        Codec::ALL.into_iter().find(|c| self.supports(*c))
    }
}

/// Cached probe (libva, then vainfo / ffmpeg, once per process).
pub fn vaapi() -> &'static Vaapi {
    static CACHE: OnceLock<Vaapi> = OnceLock::new();
    CACHE.get_or_init(probe_vaapi)
}

fn probe_vaapi() -> Vaapi {
    let mut best = Vaapi::default();
    for node in render_nodes() {
        if let Some(hw) = libva_profiles(&node)
            && score(&hw) > score(&best)
        {
            best = hw;
        }
    }
    if best.any() {
        return best;
    }
    let device = render_nodes().into_iter().next();
    let listing = vainfo_listing(device.as_deref()).or_else(ffmpeg_hwaccels);
    let Some(text) = listing else {
        return Vaapi {
            device,
            ..Vaapi::default()
        };
    };
    parse_listing(&text, device)
}

fn score(hw: &Vaapi) -> u8 {
    u8::from(hw.h264) + u8::from(hw.vp9) * 2 + u8::from(hw.av1) * 4
}

/// Codecs named in a vainfo (or similar) listing.
pub fn parse_listing(text: &str, device: Option<PathBuf>) -> Vaapi {
    let has = |codec: Codec| codec.vainfo_needles().iter().any(|n| text.contains(n));
    let vaapi_present =
        text.contains("VA-API") || text.contains("vaapi") || text.contains("VAProfile");
    Vaapi {
        device,
        av1: has(Codec::Av1),
        vp9: has(Codec::Vp9),
        // ffmpeg `-hwaccels` only says vaapi exists; H.264 is the safe
        // assumption on any GPU that exposes VA-API at all.
        h264: has(Codec::H264) || (vaapi_present && !text.contains("VAProfile")),
    }
}

fn render_nodes() -> Vec<PathBuf> {
    let dri = Path::new("/dev/dri");
    let mut nodes: Vec<PathBuf> = std::fs::read_dir(dri)
        .into_iter()
        .flatten()
        .flatten()
        .map(|e| e.path())
        .filter(|p| {
            p.file_name()
                .and_then(|n| n.to_str())
                .is_some_and(|n| n.starts_with("renderD"))
        })
        .collect();
    nodes.sort();
    nodes
}

/// VAProfile values from `va/va.h` that mean this GPU can decode the codec.
const H264_PROFILES: &[c_int] = &[5, 6, 7, 13];
const VP9_PROFILES: &[c_int] = &[19, 20, 21, 22];
const AV1_PROFILES: &[c_int] = &[32, 33];

type VaDisplay = *mut c_void;
type GetDisplayDrm = unsafe extern "C" fn(c_int) -> VaDisplay;
type Initialize = unsafe extern "C" fn(VaDisplay, *mut c_int, *mut c_int) -> c_int;
type Terminate = unsafe extern "C" fn(VaDisplay) -> c_int;
type MaxProfiles = unsafe extern "C" fn(VaDisplay) -> c_int;
type QueryProfiles = unsafe extern "C" fn(VaDisplay, *mut c_int, *mut c_int) -> c_int;

struct LibVa {
    get_display: GetDisplayDrm,
    initialize: Initialize,
    terminate: Terminate,
    max_profiles: MaxProfiles,
    query_profiles: QueryProfiles,
}

fn libva() -> Option<&'static LibVa> {
    static LIB: OnceLock<Option<LibVa>> = OnceLock::new();
    LIB.get_or_init(|| {
        // SAFETY: dlopen/dlsym with NUL-terminated names; the handles stay
        // loaded for the life of the process.
        unsafe {
            let drm = libc::dlopen(c"libva-drm.so.2".as_ptr(), libc::RTLD_NOW);
            let va = libc::dlopen(c"libva.so.2".as_ptr(), libc::RTLD_NOW);
            if drm.is_null() || va.is_null() {
                return None;
            }
            let sym = |handle: *mut c_void, name: &std::ffi::CStr| -> Option<*mut c_void> {
                let p = libc::dlsym(handle, name.as_ptr());
                (!p.is_null()).then_some(p)
            };
            Some(LibVa {
                get_display: std::mem::transmute::<*mut c_void, GetDisplayDrm>(sym(
                    drm,
                    c"vaGetDisplayDRM",
                )?),
                initialize: std::mem::transmute::<*mut c_void, Initialize>(sym(
                    va,
                    c"vaInitialize",
                )?),
                terminate: std::mem::transmute::<*mut c_void, Terminate>(sym(va, c"vaTerminate")?),
                max_profiles: std::mem::transmute::<*mut c_void, MaxProfiles>(sym(
                    va,
                    c"vaMaxNumProfiles",
                )?),
                query_profiles: std::mem::transmute::<*mut c_void, QueryProfiles>(sym(
                    va,
                    c"vaQueryConfigProfiles",
                )?),
            })
        }
    })
    .as_ref()
}

fn libva_profiles(device: &Path) -> Option<Vaapi> {
    let lib = libva()?;
    let file = std::fs::OpenOptions::new()
        .read(true)
        .write(true)
        .open(device)
        .ok()?;
    // SAFETY: `file` stays open across initialize / query / terminate.
    unsafe {
        let display = (lib.get_display)(file.as_raw_fd());
        if display.is_null() {
            return None;
        }
        let mut major = 0;
        let mut minor = 0;
        if (lib.initialize)(display, &mut major, &mut minor) != 0 {
            let _ = (lib.terminate)(display);
            return None;
        }
        let max = (lib.max_profiles)(display).max(0) as usize;
        let mut profiles = vec![0; max.max(1)];
        let mut n = 0;
        let ok = (lib.query_profiles)(display, profiles.as_mut_ptr(), &mut n) == 0;
        let _ = (lib.terminate)(display);
        if !ok {
            return None;
        }
        profiles.truncate(n.max(0) as usize);
        let has = |want: &[c_int]| profiles.iter().any(|p| want.contains(p));
        Some(Vaapi {
            device: Some(device.to_path_buf()),
            av1: has(AV1_PROFILES),
            vp9: has(VP9_PROFILES),
            h264: has(H264_PROFILES),
        })
    }
}

fn vainfo_listing(device: Option<&Path>) -> Option<String> {
    let vainfo = which("vainfo")?;
    let mut cmd = Command::new(vainfo);
    cmd.args(["--display", "drm"]);
    if let Some(dev) = device {
        cmd.arg("--device").arg(dev);
    }
    let out = crate::ffmpeg::command_output(&mut cmd, crate::ffmpeg::PROBE_TIMEOUT).ok()?;
    let mut text = String::from_utf8_lossy(&out.stdout).into_owned();
    text.push_str(&String::from_utf8_lossy(&out.stderr));
    (!text.is_empty()).then_some(text)
}

fn ffmpeg_hwaccels() -> Option<String> {
    let ffmpeg = which("ffmpeg")?;
    let mut cmd = Command::new(ffmpeg);
    cmd.args(["-hide_banner", "-hwaccels"]);
    let out = crate::ffmpeg::command_output(&mut cmd, crate::ffmpeg::PROBE_TIMEOUT).ok()?;
    Some(String::from_utf8_lossy(&out.stdout).into_owned())
}

/// First `name` on `PATH`.
pub fn which(name: &str) -> Option<PathBuf> {
    let path = std::env::var_os("PATH")?;
    std::env::split_paths(&path)
        .map(|d| d.join(name))
        .find(|p| p.is_file())
}

/// ffmpeg and ffprobe when both are on `PATH`.
pub fn ffmpeg_tools() -> Option<(PathBuf, PathBuf)> {
    Some((which("ffmpeg")?, which("ffprobe")?))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn polaris_listing_has_h264_not_av1() {
        let text = "\
VAProfileH264Main               : VAEntrypointVLD
VAProfileH264High               : VAEntrypointVLD
VAProfileHEVCMain               : VAEntrypointVLD
";
        let hw = parse_listing(text, None);
        assert!(hw.h264 && !hw.av1 && !hw.vp9);
        assert_eq!(hw.auto_target(Some(Codec::Av1)), Some(Codec::H264));
        assert_eq!(hw.auto_target(Some(Codec::H264)), Some(Codec::H264));
    }

    #[test]
    fn modern_listing_keeps_av1() {
        let text = "VAProfileAV1Profile0 : VAEntrypointVLD\nVAProfileH264High : VAEntrypointVLD\nVAProfileVP9Profile0 : VAEntrypointVLD\n";
        let hw = parse_listing(text, None);
        assert!(hw.av1 && hw.vp9 && hw.h264);
        assert_eq!(hw.auto_target(Some(Codec::Av1)), Some(Codec::Av1));
    }

    #[test]
    fn ffmpeg_hwaccels_assumes_h264_only() {
        let hw = parse_listing("Hardware acceleration methods:\nvaapi\n", None);
        assert!(hw.h264 && !hw.av1);
    }

    #[test]
    fn live_probe_does_not_claim_av1_without_a_profile() {
        let hw = vaapi();
        if hw.av1 {
            assert!(hw.device.is_some());
        }
        // A machine with no VA-API still returns a default, never a panic.
        let _ = hw.any();
    }
}
