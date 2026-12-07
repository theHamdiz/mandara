//! The login screen renders offscreen at both laptop sizes without a compositor.

use cpui::{Context, Offscreen};
use cpui_greeter::{GreeterApp, theme};

#[test]
fn greeter_renders_at_both_laptop_sizes() {
    let (light, _) = theme::themes();
    for (width, height) in [(1366.0, 768.0), (1920.0, 1080.0)] {
        let mut target = Offscreen::new(width, height, 1.0).expect("offscreen target");
        let mut ctx = Context::new(light);
        let mut app = GreeterApp::default();
        let output = ctx.frame(&mut target, &mut app);
        assert!(output.drawn, "frame at {width}×{height} was not drawn");
        let snapshot = target.snapshot();
        assert_eq!((snapshot.width, snapshot.height), (width as u32, height as u32));
    }
}
