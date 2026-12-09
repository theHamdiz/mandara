//! The login screen renders offscreen at both laptop sizes without a compositor.

use cpui::{Context, Key, Offscreen, accesskit::Role};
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
        assert_eq!(
            (snapshot.width, snapshot.height),
            (width as u32, height as u32)
        );
    }
}

#[test]
fn password_field_stays_reachable_at_720p() {
    let (light, _) = theme::themes();
    let mut target = Offscreen::new(1280.0, 720.0, 1.0).expect("offscreen target");
    let mut ctx = Context::new(light);
    let mut app = GreeterApp::default();

    ctx.frame(&mut target, &mut app);

    let accessibility = ctx.accessibility();
    let (_, password) = accessibility
        .nodes
        .iter()
        .find(|(_, node)| node.role() == Role::PasswordInput)
        .expect("password field is exposed to CPUI accessibility");
    let bounds = password.bounds().expect("password field has bounds");
    assert!(
        bounds.y0 >= 0.0,
        "password field must not start above the output"
    );
    assert!(
        bounds.y1 <= 720.0,
        "password field must remain fully visible at 720p"
    );

    let selectors = accessibility
        .nodes
        .iter()
        .filter(|(_, node)| node.role() == Role::ComboBox)
        .map(|(_, node)| node.bounds().expect("selector has bounds"))
        .collect::<Vec<_>>();
    assert!(
        !selectors.is_empty(),
        "the session selector must be exposed"
    );
    assert!(
        selectors
            .iter()
            .all(|bounds| bounds.y0 >= 0.0 && bounds.y1 <= 720.0),
        "all selectors must remain fully visible at 720p"
    );
}

#[test]
fn password_field_accepts_and_submits_text_without_losing_the_frame() {
    let (light, _) = theme::themes();
    let mut target = Offscreen::new(1366.0, 768.0, 1.0).expect("offscreen target");
    let mut ctx = Context::new(light);
    let mut app = GreeterApp::default();
    ctx.frame(&mut target, &mut app);

    let accessibility = ctx.accessibility();
    let (_, input) = accessibility
        .nodes
        .iter()
        .find(|(_, node)| node.role() == Role::PasswordInput)
        .expect("password field is exposed to CPUI accessibility");
    let bounds = input.bounds().expect("password field has bounds");
    ctx.input.pointer = Some((
        ((bounds.x0 + bounds.x1) / 2.0) as f32,
        ((bounds.y0 + bounds.y1) / 2.0) as f32,
    ));
    (ctx.input.pressed, ctx.input.down) = (true, true);
    ctx.frame(&mut target, &mut app);
    (ctx.input.released, ctx.input.down) = (true, false);
    ctx.frame(&mut target, &mut app);

    ctx.input.text.push_str("probe");
    let output = ctx.frame(&mut target, &mut app);
    assert!(
        output.drawn,
        "typing into the password field must leave a rendered frame"
    );
    assert_eq!(app.password, "probe");

    ctx.input.keys.push(Key::Enter);
    let output = ctx.frame(&mut target, &mut app);
    assert!(
        output.drawn,
        "submitting the password field must leave a rendered frame"
    );
    assert!(app.password.is_empty());
    assert!(!app.status.is_empty());
}

#[test]
fn password_field_accepts_keyboard_input_without_a_pointer_click() {
    let (light, _) = theme::themes();
    let mut target = Offscreen::new(1366.0, 768.0, 1.0).expect("offscreen target");
    let mut ctx = Context::new(light);
    let mut app = GreeterApp::default();
    ctx.frame(&mut target, &mut app);

    ctx.input.text.push_str("keyboard-first");
    let output = ctx.frame(&mut target, &mut app);

    assert!(output.drawn, "keyboard input must leave a rendered frame");
    assert_eq!(app.password, "keyboard-first");
}
