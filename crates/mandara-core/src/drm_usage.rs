//! Video memory of a process, from the DRM fdinfo of its GPU clients
//! (`/proc/<pid>/fdinfo/<fd>`).

const KIB: u64 = 1024;

/// Keys drivers use for device-local memory in fdinfo (amdgpu, then the
/// generic region name of i915, xe and others).
const VRAM_KEYS: [&str; 2] = ["drm-memory-vram", "drm-total-local0"];

/// The value of `key`.
pub fn field<'a>(fdinfo: &'a str, key: &str) -> Option<&'a str> {
    fdinfo.lines().find_map(|l| l.strip_prefix(key)?.strip_prefix(':').map(str::trim))
}

/// A size such as `141 MiB` in KiB; a bare number is bytes.
pub fn kib(size: &str) -> Option<u64> {
    let mut parts = size.split_whitespace();
    let n: u64 = parts.next()?.parse().ok()?;
    Some(match parts.next() {
        Some("KiB") => n,
        Some("MiB") => n * KIB,
        Some("GiB") => n * KIB * KIB,
        _ => n / KIB,
    })
}

/// What one client holds in video memory, in KiB. `None`: it isn't a DRM
/// client that reports any.
///
/// amdgpu counts a buffer it may discard (every Vulkan client has one of
/// about 10 MiB) once more each time it comes back after an eviction, and
/// never takes the evicted one off. On a card that others keep full the
/// figure grows without end while nothing is allocated. Its total doesn't:
/// no more than that, less what lies elsewhere now, is in video memory. Only
/// the purgeable part is counted twice, so the rest is never cut: buffers
/// that belong in system memory, and aren't in the total, may lie here too.
pub fn vram_kib(fdinfo: &str) -> Option<u64> {
    let size = |key| field(fdinfo, key).and_then(kib);
    let held = VRAM_KEYS.into_iter().find_map(size)?;
    // Older kernels report no total.
    let most = size("drm-total-vram").map(|total| total.saturating_sub(size("amd-evicted-vram").unwrap_or(0)));
    let certain = held.saturating_sub(size("drm-purgeable-vram").unwrap_or(0));
    Some(most.map_or(held, |most| held.min(most).max(certain)))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn sizes_have_units() {
        assert_eq!(["12 KiB", "12 MiB", "2 GiB", "2048", "0", "", "x KiB"].map(kib), [Some(12), Some(12 * 1024), Some(2 * 1024 * 1024), Some(2), Some(0), None, None]);
    }

    #[test]
    fn each_driver_has_its_own_key() {
        assert_eq!(vram_kib("drm-client-id:\t6661\ndrm-memory-vram:\t187036 KiB\ndrm-memory-gtt: \t4104 KiB\n"), Some(187036));
        assert_eq!(vram_kib("drm-client-id:\t7\ndrm-total-local0:\t12 MiB\n"), Some(12 * 1024));
        assert_eq!(vram_kib("drm-client-id:\t9\ndrm-memory-gtt:\t4104 KiB\n"), None);
        assert_eq!(vram_kib("pos:\t0\nflags:\t02\n"), None);
    }

    /// As read from a shell on a card that local AI models kept full.
    #[test]
    fn memory_counted_again_after_every_eviction_is_left_out() {
        let inflated = "drm-total-vram:\t240276 KiB\ndrm-shared-vram:\t135 MiB\ndrm-resident-vram:\t955608 KiB\ndrm-purgeable-vram:\t714 MiB\ndrm-memory-vram:\t955608 KiB\namd-evicted-vram:\t0 KiB\n";
        assert_eq!(vram_kib(inflated), Some(240276));
        // Part of it has been moved to system memory.
        assert_eq!(vram_kib(&inflated.replace("evicted-vram:\t0 KiB", "evicted-vram:\t100000 KiB").replace("955608", "855608")), Some(140276));
        // Buffers from elsewhere are here too: nothing of it is purgeable.
        assert_eq!(vram_kib("drm-total-vram:\t128 MiB\ndrm-purgeable-vram:\t0\ndrm-memory-vram:\t192 MiB\namd-evicted-vram:\t0 KiB\n"), Some(192 * 1024));
        assert_eq!(vram_kib("drm-total-vram:\t128 MiB\ndrm-purgeable-vram:\t100 MiB\ndrm-memory-vram:\t292 MiB\namd-evicted-vram:\t0 KiB\n"), Some(192 * 1024));
        // A figure that is possible stays as it is.
        assert_eq!(vram_kib("drm-total-vram:\t203384 KiB\ndrm-memory-vram:\t32328 KiB\namd-evicted-vram:\t150000 KiB\n"), Some(32328));
    }
}
