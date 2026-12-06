//! Named design tokens copied from `mandara-ui::kit` so CPUI Studio keeps the
//! same spacing and radius scale without linking the GPUI UI crate.
//!
//! Keep these in step with `crates/mandara-ui/src/kit.rs` until the tokens are
//! generated from the config schema in one shared crate.

/// Spacing / radius scale shared by every surface.
pub mod spacing {
    pub const XS: f32 = 4.0;
    pub const SM: f32 = 8.0;
    pub const MD: f32 = 12.0;
    pub const LG: f32 = 16.0;
    pub const XL: f32 = 20.0;
    pub const XXL: f32 = 28.0;
}

/// Text sizes, in logical pixels.
pub mod text {
    pub const CAPTION: f32 = 10.5;
    pub const LABEL: f32 = 11.0;
    pub const BODY_S: f32 = 12.0;
    pub const BODY: f32 = 13.0;
}

/// Fallback radii used before a user setting is read.
pub const FALLBACK_RADIUS: f32 = spacing::MD;
/// Fallback UI text scale (multiplied by CPUI's base body size).
pub const FALLBACK_SCALE: f32 = 1.0;

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn scale_steps_are_ordered() {
        const { assert!(spacing::XS < spacing::SM && spacing::SM < spacing::MD && spacing::MD < spacing::LG) };
    }
}
