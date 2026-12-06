//! Proves the effect backend reaches real CPUI pixels, not just a recording.

use cpui::{App, Context, Offscreen, Theme, Ui};
use mandara_effects::{CpuiPaint, CpuEffects, EffectsBackend, Glass, Rect, Rgba, Shadow};

#[derive(Default)]
struct GlassCard;

impl App for GlassCard {
    fn ui(&mut self, ui: &mut Ui<'_>) {
        ui.canvas(200, 48).paint(|p| {
            let mut paint = CpuiPaint(p);
            CpuEffects.glass(
                &mut paint,
                Rect::new(0.0, 0.0, 200.0, 48.0),
                Glass {
                    radius: 8.0,
                    tint: Rgba::hex(0x1f2937),
                    rim_width: 1.0,
                    rim: Rgba::hex(0xffffff).alpha(0.8),
                    shadow: Shadow::default(),
                },
            );
        });
    }
}

#[test]
fn cpu_glass_reaches_the_offscreen_snapshot() {
    let mut target = Offscreen::new(220.0, 60.0, 1.0).expect("offscreen target");
    let mut ctx = Context::new(Theme::light());
    let mut app = GlassCard;
    // The first frame establishes the canvas layout; the second paints into it.
    ctx.frame(&mut target, &mut app);
    let output = ctx.frame(&mut target, &mut app);
    assert!(output.drawn);

    let snapshot = target.snapshot();
    assert_eq!((snapshot.width, snapshot.height), (220, 60));
    let pixel = snapshot.pixels[10 * snapshot.width as usize + 10];
    assert_eq!(pixel & 0x00ff_ffff, 0x1f2937, "glass tint should reach the frame");
}
