//! What an English text lined up at the right costs a frame. Those rows are
//! wrapped by `bidi::paragraph`, not by GPUI, so they end at their last word;
//! a panel full of them must stay as cheap as GPUI's own text.

use std::cell::RefCell;
use std::rc::Rc;
use std::time::{Duration, Instant};

use gpui::{
    AnyElement, AnyWindowHandle, App, AppContext as _, Context, IntoElement, ParentElement as _, Render, SharedString, Styled as _, StyledText,
    TextAlign, Window, WindowOptions, div, px,
};
use mandara_ui::bidi::styled_paragraph;

#[path = "support/allocations.rs"]
mod allocations;
use allocations::allocations;

/// More captions than any panel shows at once.
const ROWS: usize = 60;
/// Frames before the count, so text is shaped and buffers have grown.
const WARM_FRAMES: usize = 8;
/// Frames timed; the fastest one is the cost without other programs' noise.
const TIMED_FRAMES: usize = 60;
/// A panel's text column.
const COLUMN_PX: f32 = 300.0;
const TEXT_PX: f32 = 12.0;
/// Heap requests one right-aligned text may add to a frame over GPUI's own.
const EXTRA_ALLOCATIONS_PER_ROW: usize = 14;

const TEXTS: [&str; 3] = [
    "Up to date",
    "Checked a few minutes ago, nothing to install",
    "Backups run every night at two and keep the last seven copies of everything in your home folder.",
];

struct Captions {
    align: TextAlign,
    draw: fn(SharedString) -> AnyElement,
}

impl Render for Captions {
    fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
        let rows = (0..ROWS).map(|i| (self.draw)(TEXTS[i % TEXTS.len()].into()));
        let column = div().flex().flex_col().w(px(COLUMN_PX)).text_size(px(TEXT_PX));
        let column = match self.align {
            TextAlign::Left => column.text_left(),
            TextAlign::Center => column.text_center(),
            TextAlign::Right => column.text_right(),
        };
        column.children(rows)
    }
}

fn gpui_text(text: SharedString) -> AnyElement {
    StyledText::new(text).into_any_element()
}

fn paragraph(text: SharedString) -> AnyElement {
    styled_paragraph(text, Vec::new())
}

/// Heap requests and time of one warm frame.
fn frame_cost(align: TextAlign, draw: fn(SharedString) -> AnyElement, cx: &mut App) -> ((usize, usize), Duration) {
    let window = cx.open_window(WindowOptions::default(), |_, cx| cx.new(|_| Captions { align, draw })).expect("a headless window");
    // The untyped handle leaves the root view free to be drawn.
    let window = AnyWindowHandle::from(window);
    window
        .update(cx, |_, window, cx| {
            let mut frame = || {
                window.refresh();
                window.draw(cx).clear(cx);
            };
            for _ in 0..WARM_FRAMES {
                frame();
            }
            let requests = allocations(&mut frame);
            let fastest = (0..TIMED_FRAMES)
                .map(|_| {
                    let start = Instant::now();
                    frame();
                    start.elapsed()
                })
                .min()
                .unwrap_or_default();
            window.remove_window();
            (requests, fastest)
        })
        .expect("the window is open")
}

#[test]
fn right_aligned_text_costs_a_frame_little_more_than_gpui_text() {
    let costs = Rc::new(RefCell::new(Vec::new()));
    let out = costs.clone();
    gpui_platform::headless().run(move |cx| {
        // The app can only quit once its loop runs.
        cx.spawn(async move |cx| {
            cx.update(|cx| {
                for (name, align, draw) in [
                    ("GPUI's text, left", TextAlign::Left, gpui_text as fn(SharedString) -> AnyElement),
                    ("paragraph, left", TextAlign::Left, paragraph),
                    ("GPUI's text, right", TextAlign::Right, gpui_text),
                    ("paragraph, right", TextAlign::Right, paragraph),
                ] {
                    let ((requests, bytes), time) = frame_cost(align, draw, cx);
                    let each = |total: f64| total / ROWS as f64;
                    eprintln!("{name}: {:.2} µs, {:.1} requests and {:.0} bytes a text", each(time.as_secs_f64() * 1e6), each(requests as f64), each(bytes as f64));
                    out.borrow_mut().push(requests);
                }
                cx.quit();
            });
        })
        .detach();
    });
    let costs = costs.borrow();
    let [_, _, old, new] = costs[..] else { panic!("four measurements, not {costs:?}") };
    assert!(old >= ROWS, "GPUI's own text stays an allocating control: {old}");
    assert!(new <= old + ROWS * EXTRA_ALLOCATIONS_PER_ROW, "{ROWS} right-aligned texts asked for memory {new} times, GPUI's own {old}");
}
