//! Studio's CPUI frame can be rendered without a compositor or a GPU.

use cpui::{Context, Offscreen};
use mandara_studio_cpui::{StudioApp, theme_bridge};

#[test]
fn studio_renders_offscreen() {
    let (light, _dark) = theme_bridge::themes();
    let mut target = Offscreen::new(800.0, 600.0, 1.0).expect("offscreen target");
    let mut ctx = Context::new(light);
    let mut app = StudioApp::default();

    let output = ctx.frame(&mut target, &mut app);
    assert!(output.drawn);

    let snapshot = target.snapshot();
    assert_eq!((snapshot.width, snapshot.height), (800, 600));
}
