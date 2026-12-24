//! Group by workspace (#377) costs nothing per frame: the sections are
//! grouped once when the switcher opens, and each frame only walks them to
//! place headers and cards, as the flat view walks its grid. What grouping
//! allocates at opening is counted here and lives only as long as the open
//! switcher.

use std::collections::HashMap;
use std::hint::black_box;
use std::time::Instant;

use mandara_compositor::{ClientInfo, NavigationModel, TagStatus, WorkspaceStatus};
use mandara_services::toplevels::Toplevel;
use mandara_ui::switcher::groups::{self, Grid, Places, Section};

#[path = "support/allocations.rs"]
mod allocations;
use allocations::allocations;

/// Frames per measurement (a two-second animation at 144 Hz).
const FRAMES: usize = 288;
/// A busy session: windows spread over nine tags or workspaces on two outputs.
const WINDOWS: usize = 40;
const SPACES: u32 = 9;

fn session(tags: bool) -> (Vec<Toplevel>, Vec<ClientInfo>, HashMap<String, NavigationModel>) {
    let outputs = ["DP-1", "HDMI-A-1"];
    let list: Vec<Toplevel> = (0..WINDOWS as u64)
        .map(|id| Toplevel { id, app_id: format!("app{}", id % 7), title: format!("window {id}"), outputs: vec![outputs[id as usize % 2].into()], activated: id == 0, ..Default::default() })
        .collect();
    let clients = list
        .iter()
        .map(|t| ClientInfo { id: t.id + 1000, app_id: t.app_id.clone(), title: t.title.clone(), monitor: t.outputs[0].clone(), tags: vec![(t.id as u32 * 5) % SPACES + 1, SPACES], focused: t.activated, ..Default::default() })
        .collect();
    let model = |active: u32| {
        if tags {
            NavigationModel::BitmaskTags { tags: (1..=SPACES).map(|id| TagStatus { id, name: String::new(), active: id == active, occupied: true, urgent: false, client_count: 1, layout: "S".into() }).collect(), active_layout: "S".into(), keymode: "default".into() }
        } else {
            NavigationModel::Workspaces { workspaces: (1..=SPACES).map(|id| WorkspaceStatus { id, name: id.to_string(), active: id == active, occupied: true, urgent: false, layout: String::new() }).collect() }
        }
    };
    let navigation = HashMap::from([(outputs[0].to_string(), model(2)), (outputs[1].to_string(), model(5))]);
    (list, clients, navigation)
}

/// One frame of the grouped view's geometry, as the switcher draws it:
/// the panel's height, the selected card, the scroll, then every header and
/// card in section order.
fn grouped_frame(grid: &Grid, sections: &[Section], selected: usize) -> f32 {
    let content = grid.height(sections);
    let (_, sy) = grid.slot(sections, selected).unwrap_or_default();
    let mut sum = groups::scroll_for(sy, grid.card_h, content, 600.0);
    let mut top = 0.0;
    for section in sections {
        sum += top;
        for k in 0..section.len {
            let (x, y) = grid.card(top, k);
            sum += x + y;
        }
        top = grid.next_top(top, section.len);
    }
    sum
}

/// The flat view's geometry for the same windows.
fn flat_frame(cols: usize, n: usize, card: (f32, f32), selected: usize) -> f32 {
    let rows = n.div_ceil(cols);
    let mut sum = rows as f32 * card.1 + ((selected % cols) as f32 + (selected / cols) as f32) * card.0;
    for i in 0..n {
        sum += (i % cols) as f32 * card.0 + (i / cols) as f32 * card.1;
    }
    sum
}

#[test]
fn grouped_frames_allocate_nothing_and_grouping_happens_once() {
    let control = allocations(|| {
        for _ in 0..FRAMES {
            black_box(Vec::<f32>::with_capacity(4));
        }
    });
    assert_eq!(control.0, FRAMES, "the counter is live");

    for tags in [false, true] {
        let (list, clients, navigation) = session(tags);
        let places = Places { clients: &clients, navigation: &navigation, positions: &[], focused_output: Some("DP-1") };
        let mut grouped = list.clone();
        // Opening: the one-off grouping, counted.
        let opening = allocations(|| {
            black_box(groups::group(&mut grouped, &places, false));
        });
        let sections = groups::group(&mut list.clone(), &places, false);
        assert_eq!(sections.iter().map(|s| s.len).sum::<usize>(), WINDOWS, "every window once");
        let grid = Grid { cols: 6, card_w: 180.0, card_h: 150.0, gap: 12.0, width: 6.0 * 180.0 + 5.0 * 12.0, rtl: false };

        let grouped_cost = allocations(|| {
            for f in 0..FRAMES {
                black_box(grouped_frame(&grid, &sections, f % WINDOWS));
            }
        });
        let flat_cost = allocations(|| {
            for f in 0..FRAMES {
                black_box(flat_frame(6, WINDOWS, (192.0, 162.0), f % WINDOWS));
            }
        });
        assert_eq!(grouped_cost, (0, 0), "grouped frames allocate nothing");
        assert_eq!(flat_cost, (0, 0));

        // Time per frame (geometry only; the elements are the same kind and
        // count, plus one header per section).
        let start = Instant::now();
        for f in 0..FRAMES * 100 {
            black_box(grouped_frame(&grid, black_box(&sections), f % WINDOWS));
        }
        let grouped_ns = start.elapsed().as_nanos() as f64 / (FRAMES * 100) as f64;
        let start = Instant::now();
        for f in 0..FRAMES * 100 {
            black_box(flat_frame(black_box(6), WINDOWS, (192.0, 162.0), f % WINDOWS));
        }
        let flat_ns = start.elapsed().as_nanos() as f64 / (FRAMES * 100) as f64;

        // Retained while open: the sections and their labels.
        let retained = sections.capacity() * size_of::<Section>() + sections.iter().map(|s| s.label.len() + s.output.as_ref().map_or(0, |o| o.len())).sum::<usize>();
        eprintln!(
            "{}: {} sections; opening {} allocations / {} B; per frame grouped {grouped_cost:?} vs flat {flat_cost:?}, {grouped_ns:.0} ns vs {flat_ns:.0} ns; retained ≈ {retained} B (Section = {} B)",
            if tags { "tags" } else { "workspaces" },
            sections.len(),
            opening.0,
            opening.1,
            size_of::<Section>()
        );
        assert!(sections.len() <= 2 * SPACES as usize);
    }
}
