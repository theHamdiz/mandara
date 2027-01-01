//! Mandara patch 37: tells the compositor which part of a frame can differ
//! from the one before (`VK_KHR_incremental_present`).
//!
//! Without it every frame marks its whole surface as changed. Mandara's bar is
//! a screen-sized surface that is clear apart from the bar, and each tick of
//! its clock had the compositor compose the whole screen again.
//!
//! The frame itself is drawn in full as ever; this is a hint about it. Beyond
//! what this frame and the last one draw ([`gpui::Scene::drawn_areas`]) both
//! are clear, so nothing there can have changed.

use ash::vk;
use gpui::{DevicePixels, DrawnAreas, Size};
use smallvec::SmallVec;

/// Edges are antialiased this far past a shape's own, in pixels.
const EDGE: f32 = 2.0;

/// Set (to anything), every frame is reported as all new.
pub const WHOLE_FRAMES_ENV: &str = "GPUI_WHOLE_FRAMES";

/// Whole pixels: left, top, right, bottom.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct Area([i32; 4]);

impl Area {
    fn whole(size: Size<DevicePixels>) -> Self {
        Self([0, 0, size.width.0, size.height.0])
    }

    /// The pixels a drawn box touches on a surface this large, if any.
    fn touched([left, top, right, bottom]: [f32; 4], size: Size<DevicePixels>) -> Option<Self> {
        // (`as` keeps what is out of range at the nearest end.)
        let low = |v: f32| ((v - EDGE).floor() as i32).max(0);
        let high = |v: f32, most: DevicePixels| ((v + EDGE).ceil() as i32).min(most.0);
        let area = Self([low(left), low(top), high(right, size.width), high(bottom, size.height)]);
        (area.0[0] < area.0[2] && area.0[1] < area.0[3]).then_some(area)
    }

    fn holds(self, other: Self) -> bool {
        let ([l, t, r, b], [ol, ot, or, ob]) = (self.0, other.0);
        l <= ol && t <= ot && r >= or && b >= ob
    }
}

/// The areas of one frame, or of two.
type Areas = SmallVec<[Area; 2 * DrawnAreas::MOST]>;

/// What a window showed last, and the hint for what it shows next.
#[derive(Default)]
pub(crate) struct Damage {
    /// The size of the last frame and what it drew; `None` before the first,
    /// and after anything that may have lost it.
    last: Option<(Size<DevicePixels>, Areas)>,
    /// Kept in place for the driver to read; `None` where it can't.
    hint: Option<Box<Hint>>,
}

/// The structs of one present, pointing at each other.
struct Hint {
    rectangles: [vk::RectLayerKHR; 2 * DrawnAreas::MOST],
    region: vk::PresentRegionKHR<'static>,
    regions: vk::PresentRegionsKHR<'static>,
}

impl Damage {
    /// For windows drawn by `device`.
    pub(crate) fn new(device: &wgpu::Device) -> Self {
        // SAFETY: the device is only asked which extensions it has on.
        let on = unsafe { device.as_hal::<wgpu::hal::api::Vulkan>() }.is_some_and(|device| device.enabled_device_extensions().contains(&ash::khr::incremental_present::NAME));
        let hint = (on && std::env::var_os(WHOLE_FRAMES_ENV).is_none()).then(|| {
            Box::new(Hint { rectangles: Default::default(), region: vk::PresentRegionKHR::default(), regions: vk::PresentRegionsKHR::default() })
        });
        Self { last: None, hint }
    }

    /// The next frame is all new.
    pub(crate) fn forget(&mut self) {
        self.last = None;
    }

    /// What can have changed with a frame that draws `drawn`; `None` for all
    /// of it.
    fn next(&mut self, drawn: &DrawnAreas, size: Size<DevicePixels>) -> Option<Areas> {
        let now: Areas = drawn.boxes().iter().filter_map(|it| Area::touched(*it, size)).collect();
        let before = self.last.replace((size, now.clone())).filter(|(was, _)| *was == size)?.1;
        let mut changed = now;
        for area in before {
            if !changed.iter().any(|other| other.holds(area)) {
                changed.push(area);
            }
        }
        if changed.is_empty() {
            // (A region without pixels would mean the whole frame.)
            changed.push(Area([0, 0, 1, 1]));
        }
        (!changed.contains(&Area::whole(size))).then_some(changed)
    }

    /// Call right before `surface` presents a frame that draws `drawn`.
    pub(crate) fn hint(&mut self, surface: &wgpu::Surface<'_>, drawn: impl FnOnce() -> DrawnAreas, size: Size<DevicePixels>) {
        if self.hint.is_none() {
            return;
        }
        let Some(changed) = self.next(&drawn(), size) else { return };
        let Some(hint) = self.hint.as_deref_mut() else { return };
        for (rectangle, Area([left, top, right, bottom])) in hint.rectangles.iter_mut().zip(&changed) {
            let extent = vk::Extent2D { width: (right - left).unsigned_abs(), height: (bottom - top).unsigned_abs() };
            *rectangle = vk::RectLayerKHR { offset: vk::Offset2D { x: *left, y: *top }, extent, layer: 0 };
        }
        hint.region = vk::PresentRegionKHR { rectangle_count: changed.len() as u32, p_rectangles: hint.rectangles.as_ptr(), ..Default::default() };
        hint.regions = vk::PresentRegionsKHR { swapchain_count: 1, p_regions: &raw const hint.region, ..Default::default() };
        // SAFETY: the surface's device has the extension on (`new`), and the
        // surface is configured: it gave out the frame to present. The boxed
        // structs stay where they are for as long as the window has a
        // surface, and are written again only before its next present, by
        // when the driver is done with them.
        unsafe {
            if let Some(surface) = surface.as_hal::<wgpu::hal::api::Vulkan>() {
                surface.set_next_present_chain((&raw mut hint.regions).cast());
            }
        }
    }
}

/// Opens `adapter`'s device with `VK_KHR_incremental_present` on. `None` where
/// there is none, or it doesn't open this way: open it as usual then.
pub(crate) fn open_device(adapter: &wgpu::Adapter, desc: &wgpu::DeviceDescriptor<'_>) -> Option<(wgpu::Device, wgpu::Queue)> {
    const NAME: &std::ffi::CStr = ash::khr::incremental_present::NAME;
    // SAFETY: the handle isn't kept. The device is opened as wgpu opens it,
    // with one extension more, which the adapter says it has.
    let open = unsafe {
        let vulkan = adapter.as_hal::<wgpu::hal::api::Vulkan>()?;
        if !vulkan.physical_device_capabilities().supports_extension(NAME) || !adapter.features().contains(desc.required_features) {
            return None;
        }
        vulkan.open_with_callback(desc.required_features, &desc.required_limits, &desc.memory_hints, Some(Box::new(|args| args.extensions.push(NAME))))
    };
    // SAFETY: opened from this adapter with what `desc` asks for.
    let made = open.map_err(|e| e.to_string()).and_then(|open| unsafe { adapter.create_device_from_hal(open, desc) }.map_err(|e| e.to_string()));
    made.inspect_err(|e| log::warn!("No present regions on this device: {e}")).ok()
}

#[cfg(test)]
mod tests {
    use super::*;

    const SCREEN: Size<DevicePixels> = Size { width: DevicePixels(3840), height: DevicePixels(2160) };
    const BAR: [f32; 4] = [0.0, 0.0, 3840.0, 60.0];

    fn next(damage: &mut Damage, drawn: &[[f32; 4]], size: Size<DevicePixels>) -> Option<Vec<[i32; 4]>> {
        damage.next(&DrawnAreas::of(drawn), size).map(|areas| areas.iter().map(|area| area.0).collect())
    }

    /// A bar that redraws itself marks the bar; what a closing panel leaves
    /// is marked too, once.
    #[test]
    fn a_frame_marks_what_it_and_the_last_one_draw() {
        let mut damage = Damage::default();
        let panel = [1000.0, 100.0, 1600.0, 900.5];
        assert_eq!(next(&mut damage, &[BAR], SCREEN), None, "the first is all new");
        assert_eq!(next(&mut damage, &[BAR], SCREEN), Some(vec![[0, 0, 3840, 62]]));
        assert_eq!(next(&mut damage, &[BAR, panel], SCREEN), Some(vec![[0, 0, 3840, 62], [998, 98, 1602, 903]]));
        assert_eq!(next(&mut damage, &[BAR], SCREEN), Some(vec![[0, 0, 3840, 62], [998, 98, 1602, 903]]), "the panel that went");
        assert_eq!(next(&mut damage, &[BAR], SCREEN), Some(vec![[0, 0, 3840, 62]]));
    }

    #[test]
    fn whole_frames_need_no_hint() {
        let mut damage = Damage::default();
        let all = [-5.0, -5.0, 4000.0, 2200.0];
        next(&mut damage, &[all], SCREEN);
        assert_eq!(next(&mut damage, &[all], SCREEN), None);
        next(&mut damage, &[BAR], SCREEN);
        next(&mut damage, &[BAR], SCREEN);
        let half = Size { width: DevicePixels(1920), ..SCREEN };
        assert_eq!(next(&mut damage, &[BAR], half), None, "another size");
        assert_eq!(next(&mut damage, &[BAR], half), Some(vec![[0, 0, 1920, 62]]));
        damage.forget();
        assert_eq!(next(&mut damage, &[BAR], half), None);
    }

    /// An empty frame after an empty one still says something: no pixels at
    /// all would mean every pixel.
    #[test]
    fn nothing_drawn_marks_one_pixel() {
        let mut damage = Damage::default();
        next(&mut damage, &[], SCREEN);
        assert_eq!(next(&mut damage, &[], SCREEN), Some(vec![[0, 0, 1, 1]]));
        assert_eq!(next(&mut damage, &[[100.0, 50.0, 110.0, 60.0]], SCREEN), Some(vec![[98, 48, 112, 62]]));
        assert_eq!(next(&mut damage, &[[5000.0, 50.0, 5010.0, 60.0]], SCREEN), Some(vec![[98, 48, 112, 62]]), "it left the screen");
    }
}
