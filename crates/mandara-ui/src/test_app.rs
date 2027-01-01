//! A real app for tests of what plugins hold outside their views: GPUI on
//! its headless platform (windows lay out but draw nothing), with the
//! shell's config, theme and hub in it. Nothing here talks to a compositor.

use std::any::Any;
use std::cell::RefCell;
use std::panic::{AssertUnwindSafe, catch_unwind, resume_unwind};
use std::rc::Rc;

use gpui::{App, AppContext as _};

use crate::hub::{GlobalHub, Hub};

/// Runs `steps` in order, each in its own update, so what one changed has
/// reached its observers, and the tasks it woke, before the next starts. A
/// failed step ends the app and fails the test.
pub(crate) fn run(steps: &'static [fn(&mut App)]) {
    let dir = tempfile::tempdir().expect("a temporary folder");
    let store = mandara_config::ConfigStore::open(dir.path().join("config.toml")).expect("a config");
    let failure: Rc<RefCell<Option<Box<dyn Any + Send>>>> = Rc::default();
    let failed = failure.clone();
    gpui_platform::headless().run(move |cx| {
        crate::state::init_state(store, cx);
        let hub = cx.new(|_| Hub::default());
        cx.set_global(GlobalHub(hub));
        cx.spawn(async move |cx| {
            for step in steps {
                if let Err(panic) = catch_unwind(AssertUnwindSafe(|| cx.update(step))) {
                    *failed.borrow_mut() = Some(panic);
                    break;
                }
                behind_the_queue().await;
            }
            cx.update(|cx| cx.quit());
        })
        .detach();
    });
    if let Some(panic) = failure.borrow_mut().take() {
        resume_unwind(panic);
    }
}

/// Lets everything already waiting for the main thread run first: this task
/// goes to the end of its queue. (Awaiting another task may not wait at all.)
async fn behind_the_queue() {
    let mut queued = false;
    std::future::poll_fn(|cx| {
        if std::mem::replace(&mut queued, true) {
            return std::task::Poll::Ready(());
        }
        cx.waker().wake_by_ref();
        std::task::Poll::Pending
    })
    .await;
}

/// Switches plugin `id` on or off in the config, as Studio does.
pub(crate) fn switch(id: &str, on: bool, cx: &mut App) {
    crate::state::config(cx).update(cx, |store, cx| {
        store.update(|c| mandara_plugins::lifecycle::set_enabled(c, id, id, on, None).expect("a switch"));
        cx.notify();
    });
}

/// One font for everything, the same on every machine.
pub(crate) fn font(cx: &mut App) {
    const FILE: &[u8] = include_bytes!("../../../vendor/gpui_wgpu/test_data/NotoSansDevanagari-Regular.ttf");
    cx.text_system().add_fonts(vec![FILE.into()]).expect("a font");
    let f = || gpui::SharedString::from("Noto Sans Devanagari");
    cx.set_global(crate::fonts::Fonts { ui: f(), display: f(), arabic: f(), mono: f(), fallbacks: Vec::new(), bar: f(), panels: f(), studio: f(), widgets: f(), scripture: f(), hadith: f(), emoji: None });
}
