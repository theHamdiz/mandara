//! What a plugin's panel reads to be browsed and searched (whole hadith
//! collections, the Qur'an with its search index) is let go shortly after
//! the panel closes, unless it is opened again before that. A command that
//! read it on its own starts the same wait.
//!
//! Nothing runs while a panel is open or once everything is let go: the one
//! timer starts with the last close.

// AI agents: follow the rules for plugin code in docs/performance.md.

use std::cell::RefCell;
use std::rc::Rc;
use std::time::Duration;

use gpui::{App, Task};

use crate::state::GlobalShell;

/// How long after its last use the content stays: long enough to close a
/// panel by mistake or look something up twice.
const KEEP: Duration = Duration::from_secs(20);

/// Whether a model's content is on show, and its wait once it isn't.
#[derive(Default)]
pub(super) struct Rest {
    open: bool,
    wait: Option<Task<()>>,
}

/// A plugin's model that holds content only its panel and commands need.
pub(super) trait Rests: Sized + 'static {
    /// The plugin.
    const ID: &'static str;

    fn rest(&mut self) -> &mut Rest;

    /// The panel opens: a chance to read again what
    /// [`Self::let_go`] dropped, off the UI thread, before it is asked for.
    fn opens(shared: &Rc<RefCell<Self>>, cx: &mut App);

    /// Drops the content that can be read again; whether there was any.
    /// Work under way keeps its own hold of what it reads.
    fn let_go(shared: &Rc<RefCell<Self>>, cx: &mut App) -> bool;
}

/// Follows the plugin's panel from now on (once per model: the panel's own
/// view lives as long as the bar, so it can't tell).
pub(super) fn follow<M: Rests>(shared: &Rc<RefCell<M>>, cx: &mut App) {
    let Some(shell) = cx.try_global::<GlobalShell>().map(|g| g.0.clone()) else { return };
    let weak = Rc::downgrade(shared);
    cx.observe(&shell, move |_, cx| {
        if let Some(shared) = weak.upgrade() {
            let open = on_show(M::ID, cx);
            shows(&shared, open, cx);
        }
    })
    .detach();
}

/// The plugin's panel is open, in the bar or floating.
fn on_show(id: &str, cx: &App) -> bool {
    cx.try_global::<GlobalShell>().is_some_and(|g| g.0.read(cx).panel.as_deref() == Some(id)) || crate::floating::is_floating(id, cx)
}

fn shows<M: Rests>(shared: &Rc<RefCell<M>>, open: bool, cx: &mut App) {
    {
        let mut m = shared.borrow_mut();
        let rest = m.rest();
        if rest.open == open {
            return;
        }
        rest.open = open;
        if open {
            rest.wait = None;
        }
    }
    if open { M::opens(shared, cx) } else { used(shared, cx) }
}

/// The content was just used: with no panel open, the wait starts afresh.
pub(super) fn used<M: Rests>(shared: &Rc<RefCell<M>>, cx: &mut App) {
    if shared.borrow_mut().rest().open {
        return;
    }
    let weak = Rc::downgrade(shared);
    let wait = cx.spawn(async move |cx| {
        cx.background_executor().timer(KEEP).await;
        cx.update(|cx| {
            let Some(shared) = weak.upgrade() else { return };
            // The last act of this task: dropping its handle ends nothing.
            let done = shared.borrow_mut().rest().wait.take();
            // A floating card opened without a word to the shell's state.
            if on_show(M::ID, cx) {
                return used(&shared, cx);
            }
            if M::let_go(&shared, cx) {
                mandara_services::memory::request_trim();
            }
            drop(done);
        });
    });
    shared.borrow_mut().rest().wait = Some(wait);
}

#[cfg(test)]
mod tests {
    use super::*;
    use gpui::TestAppContext;

    #[derive(Default)]
    struct Book {
        rest: Rest,
        text: Option<String>,
        opened: usize,
        freed: usize,
    }

    impl Rests for Book {
        const ID: &'static str = "book";

        fn rest(&mut self) -> &mut Rest {
            &mut self.rest
        }

        fn opens(shared: &Rc<RefCell<Self>>, _: &mut App) {
            shared.borrow_mut().opened += 1;
        }

        fn let_go(shared: &Rc<RefCell<Self>>, _: &mut App) -> bool {
            let mut m = shared.borrow_mut();
            let had = m.text.take().is_some();
            m.freed += usize::from(had);
            had
        }
    }

    /// Kept while the panel is open and for a while after; opening it again
    /// takes the wait back, using it starts the wait afresh, and it goes
    /// once.
    #[gpui::test]
    fn content_goes_a_while_after_the_panel(cx: &mut TestAppContext) {
        let shared = Rc::new(RefCell::new(Book { text: Some("x".into()), ..Book::default() }));
        let has = || shared.borrow().text.is_some();
        let show = |open: bool, cx: &mut TestAppContext| cx.update(|cx| shows(&shared, open, cx));
        let pass = |by: Duration, cx: &mut TestAppContext| {
            cx.executor().advance_clock(by);
            cx.run_until_parked();
        };
        show(true, cx);
        show(true, cx);
        assert_eq!(shared.borrow().opened, 1, "told once per opening");
        cx.update(|cx| used(&shared, cx));
        pass(KEEP * 3, cx);
        assert!(has(), "open");
        show(false, cx);
        pass(KEEP / 2, cx);
        show(true, cx);
        pass(KEEP * 3, cx);
        assert!(has(), "opened again in time");
        show(false, cx);
        pass(KEEP / 2, cx);
        cx.update(|cx| used(&shared, cx));
        pass(KEEP * 3 / 4, cx);
        assert!(has(), "used in between");
        pass(KEEP, cx);
        assert!(!has());
        pass(KEEP * 3, cx);
        assert_eq!(shared.borrow().freed, 1);
        assert!(shared.borrow_mut().rest().wait.is_none(), "nothing keeps running");
    }
}
