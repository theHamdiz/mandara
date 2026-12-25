//! What wakes a slider that is the visualizer, in a headless app: a sidebar
//! card follows the player only, and a live stream's position never moves,
//! so nothing else would tell it that the output sounds again.

use std::cell::RefCell;
use std::rc::Rc;

use gpui::{App, AppContext as _, Context, Entity, Subscription};
use mandara_config::ShellConfig;
use mandara_config::desktop::SliderVisualizer;
use mandara_ui::hub::{GlobalHub, Hub};
use mandara_ui::slider_visualizer::{Kind, follow_output};

/// A card with the playing track's slider, and how often it was woken.
struct Card {
    woken: usize,
    _follows: Option<Subscription>,
}

impl Card {
    fn new(cx: &mut App) -> Entity<Self> {
        let card = cx.new(|cx: &mut Context<Self>| Self { woken: 0, _follows: follow_output(Kind::Progress, cx) });
        cx.observe(&card, |card, cx| card.update(cx, |c, _| c.woken += 1)).detach();
        card
    }
}

fn setting(slider_visualizer: SliderVisualizer) {
    let mut cfg = ShellConfig::default();
    cfg.style.slider_visualizer = slider_visualizer;
    mandara_ui::style::apply(&cfg);
}

#[test]
fn unmuting_a_live_stream_wakes_its_card() {
    let seen: Rc<RefCell<Vec<(&str, usize, usize)>>> = Rc::default();
    let out = seen.clone();
    gpui_platform::headless().run(move |cx| {
        let hub = cx.new(|_| Hub::default());
        cx.set_global(GlobalHub(hub.clone()));
        setting(SliderVisualizer::Progress);
        let card = Card::new(cx);
        // Each step runs in its own update, so its effects have settled.
        cx.spawn(async move |cx| {
            let mut last = 0;
            let mut step = |what: &'static str, wakes: usize, change: &dyn Fn(&mut Hub), cx: &mut gpui::AsyncApp| {
                hub.update(cx, |h, cx| {
                    change(h);
                    cx.notify();
                });
                let woken = cx.update(|cx| card.read(cx).woken);
                out.borrow_mut().push((what, wakes, woken - last));
                last = woken;
            };
            step("a stream opens", 1, &|h| h.audio.playback_active = true, cx);
            step("the output is muted", 1, &|h| h.audio.output.muted = true, cx);
            step("and unmuted", 1, &|h| h.audio.output.muted = false, cx);
            step("everything is muted", 1, &|h| h.audio.all_muted = true, cx);
            step("the volume alone changes", 0, &|h| h.audio.output.volume = 0.3, cx);
            step("nothing changes", 0, &|_| (), cx);
            setting(SliderVisualizer::Off);
            step("not marked: as it always was", 0, &|h| h.audio.all_muted = false, cx);
            cx.update(|cx| cx.quit());
        })
        .detach();
    });
    let seen = seen.borrow();
    assert_eq!(seen.len(), 7);
    for (what, wakes, woken) in seen.iter() {
        assert_eq!(woken, wakes, "{what}");
    }
}
