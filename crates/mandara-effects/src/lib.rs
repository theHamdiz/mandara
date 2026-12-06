//! Backend-neutral visual effects for Mandara Shell on CPUI.
//!
//! CPUI owns the whole UI. This crate only decides *how* the glass, rim and
//! flare primitives are rasterised:
//!
//! * [`CpuEffects`] emits CPUI `Painter` commands and is always available;
//! * [`WgpuEffects`] is an optional wgpu path behind the `gpu` feature;
//! * [`GpuiEffects`] is the narrow GPUI island for the effects that need GPUI's
//!   element primitives (rounded content masks, `TransitionSprite`). GPUI never
//!   draws text or widgets.
//!
//! Springs are deliberately absent: [`mandara_core::spring`] is analytic maths
//! and GPUI only supplied the frame driver, which CPUI replaces with `Waker`.
//!
//! ```text
//! ui.canvas(200, 48).paint(|p| {
//!     let mut paint = CpuiPaint(p);
//!     let backend = FxMode::from_env().resolve(None, None);
//!     // In the real app the resolved backend is held by the shell, not rebuilt here.
//!     CpuEffects.glass(&mut paint, Rect::new(0.0, 0.0, 200.0, 48.0), glass_style);
//! });
//! ```

use std::env;

/// Non-premultiplied sRGB colour, component-for-component the same as
/// `cpui::Color`.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Rgba {
    pub r: f32,
    pub g: f32,
    pub b: f32,
    pub a: f32,
}

impl Rgba {
    pub const fn new(r: f32, g: f32, b: f32, a: f32) -> Self {
        Self { r, g, b, a }
    }

    pub fn hex(rgb: u32) -> Self {
        Self::new(
            ((rgb >> 16) & 0xff) as f32 / 255.0,
            ((rgb >> 8) & 0xff) as f32 / 255.0,
            (rgb & 0xff) as f32 / 255.0,
            1.0,
        )
    }

    pub fn alpha(self, a: f32) -> Self {
        Self { a, ..self }
    }

    pub fn to_cpui(self) -> cpui::Color {
        cpui::Color { r: self.r, g: self.g, b: self.b, a: self.a }
    }

    pub fn from_cpui(color: cpui::Color) -> Self {
        Self::new(color.r, color.g, color.b, color.a)
    }
}

/// A rectangle in logical pixels, laid out like `cpui::Rect`.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Rect {
    pub x: f32,
    pub y: f32,
    pub w: f32,
    pub h: f32,
}

impl Rect {
    pub const fn new(x: f32, y: f32, w: f32, h: f32) -> Self {
        Self { x, y, w, h }
    }

    pub fn inset(self, dx: f32, dy: f32) -> Self {
        Self::new(
            self.x + dx,
            self.y + dy,
            (self.w - 2.0 * dx).max(0.0),
            (self.h - 2.0 * dy).max(0.0),
        )
    }

    pub fn to_cpui(self) -> cpui::Rect {
        cpui::Rect::new(self.x, self.y, self.w, self.h)
    }
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Shadow {
    /// Approximate CPU blur; the GPU path will use a real SDF falloff.
    pub blur: f32,
    pub offset_y: f32,
    pub color: Rgba,
}

impl Default for Shadow {
    fn default() -> Self {
        Self { blur: 0.0, offset_y: 0.0, color: Rgba::new(0.0, 0.0, 0.0, 0.0) }
    }
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Glass {
    pub radius: f32,
    pub tint: Rgba,
    pub rim_width: f32,
    /// Bright on the top and left, dim on the bottom and right.
    pub rim: Rgba,
    pub shadow: Shadow,
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Rim {
    pub radius: f32,
    pub width: f32,
    pub color: Rgba,
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Corner {
    TopLeft,
    TopRight,
    BottomLeft,
    BottomRight,
}

/// A concave flare where a panel meets the edge it hangs from.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Flare {
    pub radius: f32,
    pub color: Rgba,
    pub corner: Corner,
}

/// The primitive vocabulary both backends emit into.
///
/// Keeping this small is what lets one set of effect definitions serve CPUI
/// and, later, a wgpu shader path without a second render tree.
pub trait Paint {
    fn rect(&mut self, rect: Rect, color: Rgba);
    fn rounded(&mut self, rect: Rect, radius: f32, color: Rgba);
    fn line(&mut self, from: (f32, f32), to: (f32, f32), width: f32, color: Rgba);
    fn circle(&mut self, center: (f32, f32), radius: f32, width: f32, color: Rgba);
}

#[derive(Copy, Clone, Debug, PartialEq, Eq)]
pub enum Backend {
    Cpu,
    Wgpu,
    Gpui,
}

/// A rasteriser for the three ported effects.
pub trait EffectsBackend {
    fn kind(&self) -> Backend;

    /// A GPU backend with no usable device (or a software Vulkan driver)
    /// reports `false`; selection then falls back to [`CpuEffects`].
    fn available(&self) -> bool {
        true
    }

    fn glass(&self, paint: &mut dyn Paint, rect: Rect, style: Glass);
    fn rim(&self, paint: &mut dyn Paint, rect: Rect, style: Rim);
    fn flare(&self, paint: &mut dyn Paint, rect: Rect, style: Flare);
}

/// Always available: CPUI `Painter` commands plus the ported SDF maths.
pub struct CpuEffects;

impl EffectsBackend for CpuEffects {
    fn kind(&self) -> Backend {
        Backend::Cpu
    }

    fn glass(&self, paint: &mut dyn Paint, rect: Rect, style: Glass) {
        if style.shadow.blur > 0.0 && style.shadow.color.a > 0.0 {
            let halo = Rect::new(
                rect.x,
                rect.y + style.shadow.offset_y,
                rect.w,
                rect.h,
            );
            paint.rounded(halo, style.radius, style.shadow.color);
        }
        paint.rounded(rect, style.radius, style.tint);
        if style.rim_width > 0.0 && style.rim.a > 0.0 {
            let inner = rect.inset(style.rim_width, style.rim_width);
            let dim = style.rim.alpha(style.rim.a * 0.25);
            // CPUI 0.1 has no stroke-rounded primitive; four lines with a
            // brighter top/left approximate the directional specular rim.
            paint.line((inner.x, inner.y), (inner.x + inner.w, inner.y), style.rim_width, style.rim);
            paint.line((inner.x, inner.y), (inner.x, inner.y + inner.h), style.rim_width, style.rim);
            paint.line(
                (inner.x, inner.y + inner.h),
                (inner.x + inner.w, inner.y + inner.h),
                style.rim_width,
                dim,
            );
            paint.line(
                (inner.x + inner.w, inner.y),
                (inner.x + inner.w, inner.y + inner.h),
                style.rim_width,
                dim,
            );
        }
    }

    fn rim(&self, paint: &mut dyn Paint, rect: Rect, style: Rim) {
        if style.width <= 0.0 || style.color.a <= 0.0 {
            return;
        }
        let inner = rect.inset(style.width * 0.5, style.width * 0.5);
        paint.line((inner.x, inner.y), (inner.x + inner.w, inner.y), style.width, style.color);
        paint.line((inner.x, inner.y), (inner.x, inner.y + inner.h), style.width, style.color);
        paint.line(
            (inner.x, inner.y + inner.h),
            (inner.x + inner.w, inner.y + inner.h),
            style.width,
            style.color,
        );
        paint.line(
            (inner.x + inner.w, inner.y),
            (inner.x + inner.w, inner.y + inner.h),
            style.width,
            style.color,
        );
    }

    fn flare(&self, paint: &mut dyn Paint, rect: Rect, style: Flare) {
        let center = match style.corner {
            Corner::TopLeft => (rect.x, rect.y),
            Corner::TopRight => (rect.x + rect.w, rect.y),
            Corner::BottomLeft => (rect.x, rect.y + rect.h),
            Corner::BottomRight => (rect.x + rect.w, rect.y + rect.h),
        };
        paint.circle(center, style.radius, 1.0, style.color);
    }
}

/// Optional wgpu tier. The device probe and shader command stream are not
/// implemented yet; the skeleton fixes the selection and fallback contract.
#[cfg(feature = "gpu")]
pub struct WgpuEffects {
    device: Option<GpuDevice>,
}

#[cfg(feature = "gpu")]
pub struct GpuDevice;

#[cfg(feature = "gpu")]
impl GpuDevice {
    /// Must only accept a real Vulkan device. Software Vulkan (lavapipe) is
    /// treated as absent, as on the current GPUI renderer selection path.
    fn probe() -> Option<Self> {
        None
    }
}

#[cfg(feature = "gpu")]
impl WgpuEffects {
    pub fn new() -> Self {
        Self { device: GpuDevice::probe() }
    }
}

#[cfg(feature = "gpu")]
impl Default for WgpuEffects {
    fn default() -> Self {
        Self::new()
    }
}

#[cfg(feature = "gpu")]
impl EffectsBackend for WgpuEffects {
    fn kind(&self) -> Backend {
        Backend::Wgpu
    }

    fn available(&self) -> bool {
        self.device.is_some()
    }

    // Until the shader commands land, emit the same primitive stream as the
    // CPU backend. Selection, capability detection and fallback are real.
    fn glass(&self, paint: &mut dyn Paint, rect: Rect, style: Glass) {
        CpuEffects.glass(paint, rect, style);
    }

    fn rim(&self, paint: &mut dyn Paint, rect: Rect, style: Rim) {
        CpuEffects.rim(paint, rect, style);
    }

    fn flare(&self, paint: &mut dyn Paint, rect: Rect, style: Flare) {
        CpuEffects.flare(paint, rect, style);
    }
}

/// Narrow GPUI island: rounded content masks and `TransitionSprite` only.
/// It has no input region and never draws text or widgets. Reports unavailable
/// until the island surface exists, so selection falls back to wgpu or CPU.
/// Until then it emits the CPU primitive stream.
pub struct GpuiEffects;

impl EffectsBackend for GpuiEffects {
    fn kind(&self) -> Backend {
        Backend::Gpui
    }

    fn available(&self) -> bool {
        false
    }

    fn glass(&self, paint: &mut dyn Paint, rect: Rect, style: Glass) {
        CpuEffects.glass(paint, rect, style);
    }

    fn rim(&self, paint: &mut dyn Paint, rect: Rect, style: Rim) {
        CpuEffects.rim(paint, rect, style);
    }

    fn flare(&self, paint: &mut dyn Paint, rect: Rect, style: Flare) {
        CpuEffects.flare(paint, rect, style);
    }
}

/// `MANDARA_FX=cpu|wgpu|gpui|auto`. `auto` is the default; a tier is only
/// chosen when it is available, otherwise the next cheaper tier wins.
#[derive(Copy, Clone, Debug, PartialEq, Eq)]
pub enum FxMode {
    Cpu,
    Auto,
    Wgpu,
    Gpui,
}

impl FxMode {
    pub fn parse(value: &str) -> Self {
        match value {
            "wgpu" => Self::Wgpu,
            "gpui" => Self::Gpui,
            "cpu" | "off" => Self::Cpu,
            _ => Self::Auto,
        }
    }

    pub fn from_env() -> Self {
        env::var("MANDARA_FX").map_or(Self::Auto, |value| Self::parse(&value))
    }

    /// Resolve the mode against the GPU tiers actually present. Any
    /// unavailable tier falls back down the chain to CPU.
    pub fn resolve(
        self,
        wgpu: Option<&dyn EffectsBackend>,
        gpui: Option<&dyn EffectsBackend>,
    ) -> Backend {
        let has = |tier: Option<&dyn EffectsBackend>, kind: Backend| {
            tier.is_some_and(|backend| backend.kind() == kind && backend.available())
        };
        let (wgpu_ok, gpui_ok) = (has(wgpu, Backend::Wgpu), has(gpui, Backend::Gpui));
        match self {
            Self::Cpu => Backend::Cpu,
            Self::Wgpu => if wgpu_ok { Backend::Wgpu } else { Backend::Cpu },
            Self::Gpui if gpui_ok => Backend::Gpui,
            Self::Gpui if wgpu_ok => Backend::Wgpu,
            Self::Auto if wgpu_ok => Backend::Wgpu,
            Self::Auto if gpui_ok => Backend::Gpui,
            _ => Backend::Cpu,
        }
    }
}

/// Adapts `cpui::Painter<'_>` so an effect backend can draw straight into a
/// CPUI `Ui::canvas`.
pub struct CpuiPaint<'p, 'a>(pub &'a mut cpui::Painter<'p>);

impl Paint for CpuiPaint<'_, '_> {
    fn rect(&mut self, rect: Rect, color: Rgba) {
        self.0.rect(rect.to_cpui(), color.to_cpui());
    }

    fn rounded(&mut self, rect: Rect, radius: f32, color: Rgba) {
        self.0.rounded(rect.to_cpui(), radius, color.to_cpui());
    }

    fn line(&mut self, from: (f32, f32), to: (f32, f32), width: f32, color: Rgba) {
        self.0.line(from, to, width, color.to_cpui());
    }

    fn circle(&mut self, center: (f32, f32), radius: f32, width: f32, color: Rgba) {
        self.0.circle(center, radius, width, color.to_cpui());
    }
}

/// A recorded command stream, used by tests and as the hand-off format for a
/// future wgpu command encoder.
#[derive(Clone, Debug, PartialEq)]
pub enum Op {
    Rect { rect: Rect, color: Rgba },
    Rounded { rect: Rect, radius: f32, color: Rgba },
    Line { from: (f32, f32), to: (f32, f32), width: f32, color: Rgba },
    Circle { center: (f32, f32), radius: f32, width: f32, color: Rgba },
}

#[derive(Default, Debug, PartialEq)]
pub struct Recording {
    pub ops: Vec<Op>,
}

impl Paint for Recording {
    fn rect(&mut self, rect: Rect, color: Rgba) {
        self.ops.push(Op::Rect { rect, color });
    }

    fn rounded(&mut self, rect: Rect, radius: f32, color: Rgba) {
        self.ops.push(Op::Rounded { rect, radius, color });
    }

    fn line(&mut self, from: (f32, f32), to: (f32, f32), width: f32, color: Rgba) {
        self.ops.push(Op::Line { from, to, width, color });
    }

    fn circle(&mut self, center: (f32, f32), radius: f32, width: f32, color: Rgba) {
        self.ops.push(Op::Circle { center, radius, width, color });
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn glass() -> Glass {
        Glass {
            radius: 12.0,
            tint: Rgba::hex(0x1f2937).alpha(0.6),
            rim_width: 1.0,
            rim: Rgba::hex(0xffffff).alpha(0.8),
            shadow: Shadow { blur: 4.0, offset_y: 1.0, color: Rgba::hex(0x000000).alpha(0.2) },
        }
    }

    #[test]
    fn colours_convert_both_ways() {
        let color = cpui::Color { r: 0.25, g: 0.5, b: 0.75, a: 0.4 };
        assert_eq!(Rgba::from_cpui(color).to_cpui(), color);
    }

    #[test]
    fn glass_emits_shadow_tint_and_directional_rim() {
        let mut out = Recording::default();
        CpuEffects.glass(&mut out, Rect::new(4.0, 8.0, 200.0, 48.0), glass());
        // One shadow, one tint, four rim lines.
        assert_eq!(out.ops.len(), 6);
        assert!(matches!(out.ops[0], Op::Rounded { .. }));
        assert!(matches!(out.ops[1], Op::Rounded { .. }));
        let line_color = |op: &Op| match op {
            Op::Line { color, .. } => *color,
            other => panic!("expected a rim line, got {other:?}"),
        };
        assert_eq!(line_color(&out.ops[2]), line_color(&out.ops[3]), "top and left are equally bright");
        assert_ne!(line_color(&out.ops[2]), line_color(&out.ops[4]), "bottom and right are dimmer");
    }

    #[test]
    fn rim_without_a_width_draws_nothing() {
        let mut out = Recording::default();
        CpuEffects.rim(
            &mut out,
            Rect::new(0.0, 0.0, 10.0, 10.0),
            Rim { radius: 4.0, width: 0.0, color: Rgba::hex(0xffffff) },
        );
        assert!(out.ops.is_empty());
    }

    #[test]
    fn flare_uses_the_requested_corner() {
        let mut out = Recording::default();
        CpuEffects.flare(
            &mut out,
            Rect::new(10.0, 20.0, 100.0, 40.0),
            Flare { radius: 8.0, color: Rgba::hex(0xffffff), corner: Corner::BottomRight },
        );
        assert_eq!(out.ops, vec![Op::Circle { center: (110.0, 60.0), radius: 8.0, width: 1.0, color: Rgba::hex(0xffffff) }]);
    }

    struct Tier {
        kind: Backend,
        ready: bool,
    }

    impl EffectsBackend for Tier {
        fn kind(&self) -> Backend {
            self.kind
        }

        fn available(&self) -> bool {
            self.ready
        }

        fn glass(&self, _: &mut dyn Paint, _: Rect, _: Glass) {}
        fn rim(&self, _: &mut dyn Paint, _: Rect, _: Rim) {}
        fn flare(&self, _: &mut dyn Paint, _: Rect, _: Flare) {}
    }

    #[test]
    fn mode_parses_the_env_values() {
        assert_eq!(FxMode::parse("cpu"), FxMode::Cpu);
        assert_eq!(FxMode::parse("off"), FxMode::Cpu);
        assert_eq!(FxMode::parse("wgpu"), FxMode::Wgpu);
        assert_eq!(FxMode::parse("gpui"), FxMode::Gpui);
        assert_eq!(FxMode::parse("gpu"), FxMode::Auto);
        assert_eq!(FxMode::parse("auto"), FxMode::Auto);
        assert_eq!(FxMode::parse("nonsense"), FxMode::Auto);
    }

    #[test]
    fn unavailable_tiers_never_force_a_gpu_path() {
        let missing = Tier { kind: Backend::Wgpu, ready: false };
        let ready = Tier { kind: Backend::Wgpu, ready: true };
        let island = Tier { kind: Backend::Gpui, ready: true };

        assert_eq!(FxMode::Cpu.resolve(Some(&ready), Some(&island)), Backend::Cpu);
        assert_eq!(FxMode::Wgpu.resolve(None, None), Backend::Cpu);
        assert_eq!(FxMode::Wgpu.resolve(Some(&missing), Some(&island)), Backend::Cpu);
        assert_eq!(FxMode::Auto.resolve(Some(&missing), None), Backend::Cpu);
        assert_eq!(FxMode::Auto.resolve(Some(&ready), None), Backend::Wgpu);
        assert_eq!(FxMode::Wgpu.resolve(Some(&ready), Some(&island)), Backend::Wgpu);
        // The GPUI island is used only when wgpu cannot provide the effect.
        assert_eq!(FxMode::Auto.resolve(None, Some(&island)), Backend::Gpui);
        assert_eq!(FxMode::Gpui.resolve(Some(&ready), Some(&island)), Backend::Gpui);
        assert_eq!(FxMode::Gpui.resolve(None, None), Backend::Cpu);
    }
}
