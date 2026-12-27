use super::*;

fn rect(x: f32, y: f32, w: f32, h: f32) -> Bounds<Pixels> {
    Bounds { origin: point(px(x), px(y)), size: size(px(w), px(h)) }
}

/// What a frame sends: `None` when nothing changed, else the region.
fn frame(registry: &BlurRegistry, draw: impl FnOnce(&BlurLayer)) -> Option<Vec<IRect>> {
    registry.begin();
    draw(&registry.layer(true));
    let mut sent = None;
    registry.flush_with(|rows| {
        let int = |v: Pixels| f32::from(v) as i32;
        sent = Some(rows.unwrap_or_default().iter().map(|b| (int(b.origin.x), int(b.origin.y), int(b.size.width), int(b.size.height))).collect());
    });
    sent
}

fn area(rows: &[IRect]) -> i32 {
    rows.iter().map(|r| r.2 * r.3).sum()
}

#[test]
fn a_steady_shape_is_sent_once() {
    let blur = BlurRegistry::new();
    let pill = |l: &BlurLayer| l.rounded(rect(8.0, 4.0, 200.0, 36.0), Corners::all(px(18.0)));
    assert!(frame(&blur, pill).is_some());
    assert_eq!(frame(&blur, pill), None);
    let moved = frame(&blur, |l| l.rounded(rect(8.0, 4.0, 240.0, 36.0), Corners::all(px(18.0))));
    assert!(moved.is_some(), "a morph is followed");
    assert_eq!(frame(&blur, |_| {}), Some(Vec::new()), "gone: the blur is taken back");
    assert_eq!(frame(&blur, |_| {}), None);
}

#[test]
fn a_material_that_is_not_blurred_registers_nothing() {
    let blur = BlurRegistry::new();
    let sent = frame(&blur, |_| {
        let off = blur.layer(false);
        off.rect(rect(0.0, 0.0, 100.0, 40.0));
        off.flare(0.0, 40.0, 16.0, FlareCenter::BottomRight);
        off.drawer(Edge::Top, (0.0, 0.0, 100.0, 40.0), DrawerEnd::BUTT, DrawerEnd::BUTT, 1.0);
    });
    assert_eq!(sent, None);
}

#[test]
fn a_frame_that_was_never_painted_leaves_nothing_behind() {
    let blur = BlurRegistry::new();
    blur.layer(true).rect(rect(0.0, 0.0, 10.0, 10.0));
    assert_eq!(frame(&blur, |l| l.rect(rect(50.0, 0.0, 10.0, 10.0))), Some(vec![(50, 0, 10, 10)]));
}

#[test]
fn round_corners_stay_inside_the_shape() {
    let blur = BlurRegistry::new();
    let rows = frame(&blur, |l| l.rounded(rect(10.0, 20.0, 100.0, 40.0), Corners::all(px(20.0)))).unwrap();
    // A full pill: its area is the circle's plus the middle's.
    let exact = 60.0 * 40.0 + std::f32::consts::PI * 400.0;
    assert!((area(&rows) as f32 - exact).abs() < 0.01 * exact, "{} against {exact}", area(&rows));
    for &(x, y, w, h) in &rows {
        assert!(x >= 10 && x + w <= 110 && y >= 20 && y + h <= 60);
        assert_eq!(x - 10, 110 - (x + w), "both sides alike");
    }
    // Rows never overlap and never leave a gap.
    for pair in rows.windows(2) {
        assert_eq!(pair[0].1 + pair[0].3, pair[1].1);
    }
}

#[test]
fn square_and_cut_corners() {
    let blur = BlurRegistry::new();
    assert_eq!(frame(&blur, |l| l.rect(rect(0.0, 0.0, 300.0, 40.0))), Some(vec![(0, 0, 300, 40)]));
    let rows = frame(&blur, |l| l.outline(Outline { bounds: rect(0.0, 0.0, 30.0, 30.0), corners: Corners::all(px(3.0)), cut: true })).unwrap();
    assert_eq!(rows, vec![(3, 0, 24, 1), (2, 1, 26, 1), (1, 2, 28, 1), (0, 3, 30, 24), (1, 27, 28, 1), (2, 28, 26, 1), (3, 29, 24, 1)]);
}

#[test]
fn neighbours_share_their_edge_at_a_fractional_scale() {
    let blur = BlurRegistry::new();
    let rows = frame(&blur, |l| {
        l.rect(rect(0.0, 0.0, 300.0, 40.67));
        l.rect(rect(50.0, 40.67, 100.0, 200.0));
    })
    .unwrap();
    assert_eq!(rows, vec![(0, 0, 300, 41), (50, 41, 100, 200)]);
}

#[test]
fn a_flare_hugs_the_corner_opposite_its_arc() {
    let r = 16;
    for (center, left, top) in [
        (FlareCenter::BottomRight, true, true),
        (FlareCenter::BottomLeft, false, true),
        (FlareCenter::TopRight, true, false),
        (FlareCenter::TopLeft, false, false),
    ] {
        let blur = BlurRegistry::new();
        let rows = frame(&blur, |l| l.flare(100.0, 40.0, r as f32, center)).unwrap();
        let exact = (r * r) as f32 * (1.0 - std::f32::consts::FRAC_PI_4);
        assert!((area(&rows) as f32 - exact).abs() < 5.0, "{center:?}: {} against {exact}", area(&rows));
        let widest = rows.iter().max_by_key(|row| row.2).unwrap();
        assert_eq!(widest.1, if top { 40 } else { 40 + r - 1 }, "{center:?}");
        for &(x, _, w, _) in &rows {
            assert_eq!(if left { x } else { x + w }, if left { 100 } else { 100 + r }, "{center:?}");
        }
    }
}

#[test]
fn a_drawer_is_its_body_and_two_flares() {
    let blur = BlurRegistry::new();
    let end = DrawerEnd::flared(12.0, 10.0);
    let rows = frame(&blur, |l| l.drawer(Edge::Top, (100.0, 40.0, 200.0, 300.0), end, end, 1.0)).unwrap();
    let left = rows.iter().map(|r| r.0).min().unwrap();
    let right = rows.iter().map(|r| r.0 + r.2).max().unwrap();
    // A flare's tip is thinner than a pixel, so its first row is shorter.
    assert_eq!((left, right), (93, 307));
    assert_eq!(rows.iter().map(|r| r.1 + r.3).max(), Some(340));
}

#[test]
fn a_part_and_the_rest_make_the_whole() {
    let window = Outline { bounds: rect(0.0, 0.0, 200.0, 100.0), corners: Corners::all(px(12.0)), cut: false };
    // A sidebar at the start, set in from the window's edges, and one that
    // fills its side to the corners.
    for (inner, corners) in [(rect(8.0, 8.0, 60.0, 84.0), 9.0), (rect(0.0, 0.0, 60.0, 100.0), 9.0), (rect(140.0, 30.0, 60.0, 70.0), 0.0)] {
        let sidebar = Outline { bounds: inner, corners: Corners::all(px(corners)), cut: false };
        let region = |draw: &dyn Fn(&BlurLayer)| frame(&BlurRegistry::new(), draw).unwrap();
        let whole = region(&|l| l.outline(window));
        let inside = region(&|l| l.part(window, sidebar, true));
        let rest = region(&|l| l.part(window, sidebar, false));
        assert!(area(&inside) > 0 && area(&rest) > 0);
        assert_eq!(area(&inside) + area(&rest), area(&whole));
        for a in &inside {
            for b in &rest {
                let apart = a.0 + a.2 <= b.0 || b.0 + b.2 <= a.0 || a.1 + a.3 <= b.1 || b.1 + b.3 <= a.1;
                assert!(apart, "{a:?} meets {b:?}");
            }
        }
    }
}

#[test]
fn a_part_outside_the_window_changes_nothing() {
    let window = Outline { bounds: rect(0.0, 0.0, 100.0, 50.0), corners: Corners::default(), cut: false };
    let gone = Outline { bounds: rect(0.0, 0.0, 0.0, 0.0), ..window };
    assert_eq!(frame(&BlurRegistry::new(), |l| l.part(window, gone, false)), Some(vec![(0, 0, 100, 50)]));
    assert_eq!(frame(&BlurRegistry::new(), |l| l.part(window, gone, true)), None);
}
