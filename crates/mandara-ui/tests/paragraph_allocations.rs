//! What an Arabic text, and an English one lined up at the right, costs a frame. Those
//! rows are wrapped by `bidi::paragraph`, not by GPUI, so they end at their last
//! word; a panel full of them must stay as cheap as GPUI's own text.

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

type Texts = [&'static str; 3];

const ENGLISH: Texts = [
    "Up to date",
    "Checked a few minutes ago, nothing to install",
    "Backups run every night at two and keep the last seven copies of everything in your home folder.",
];

/// The same in Arabic, with a number and a Latin name in it.
const ARABIC: Texts = [
    "محدَّث",
    "جرى التحقق قبل 5 دقائق، ولا شيء للتثبيت",
    "تعمل النسخ الاحتياطية كل ليلة عند الثانية وتحتفظ بآخر سبع نسخ من كل ما في مجلد المنزل على قرص Harbour.",
];

struct Captions {
    texts: Texts,
    align: TextAlign,
    draw: fn(SharedString) -> AnyElement,
}

impl Render for Captions {
    fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
        let rows = (0..ROWS).map(|i| (self.draw)(self.texts[i % self.texts.len()].into()));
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
fn frame_cost(texts: Texts, align: TextAlign, draw: fn(SharedString) -> AnyElement, cx: &mut App) -> ((usize, usize), Duration) {
    let window = cx.open_window(WindowOptions::default(), |_, cx| cx.new(|_| Captions { texts, align, draw })).expect("a headless window");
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

/// The requests of a frame of `texts` lined up on each side, in the order
/// GPUI's left, a paragraph's left, GPUI's right, a paragraph's right.
fn costs(texts: Texts) -> [usize; 4] {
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
                    let ((requests, bytes), time) = frame_cost(texts, align, draw, cx);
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
    costs[..].try_into().unwrap_or_else(|_| panic!("four measurements, not {costs:?}"))
}

/// One test: the headless app runs once at a time.
#[test]
fn text_costs_a_frame_little_more_than_gpui_text() {
    eprintln!("English");
    let [_, _, old, new] = costs(ENGLISH);
    assert!(old >= ROWS, "GPUI's own text stays an allocating control: {old}");
    assert!(new <= old + ROWS * EXTRA_ALLOCATIONS_PER_ROW, "{ROWS} right-aligned texts asked for memory {new} times, GPUI's own {old}");
    eprintln!("Arabic");
    let _language = mandara_i18n::scoped(Some(mandara_i18n::Lang::Ar));
    let [_, _, old, new] = costs(ARABIC);
    assert!(old >= ROWS, "GPUI's own text stays an allocating control: {old}");
    assert!(new <= old + ROWS * EXTRA_ALLOCATIONS_PER_ROW, "{ROWS} Arabic texts asked for memory {new} times, GPUI's own {old}");
}
