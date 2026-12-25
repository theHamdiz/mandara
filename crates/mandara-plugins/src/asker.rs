//! Who asked for a command, for one that must not run late.
//!
//! `mandara msg` waits a while for its answer and then says that none came.
//! Whoever hears that asks again, so a command that was still waiting for
//! something (a game whose save is being read) must not run after all. Both
//! sides settle it here, in one step: either the command began, and its
//! answer is waited for, or the asker gave up, and it never begins.
//!
//! Only commands that call [`Asker::begin`] can be given up. Every other one
//! finishes whether anybody still waits for it or not.

use std::cell::RefCell;
use std::sync::Arc;
use std::sync::atomic::{AtomicU8, Ordering};

const WAITS: u8 = 0;
const BEGUN: u8 = 1;
const GAVE_UP: u8 = 2;

thread_local! {
    static CURRENT: RefCell<Option<Asker>> = const { RefCell::new(None) };
}

#[derive(Clone, Debug, Default)]
pub struct Asker(Arc<AtomicU8>);

impl Asker {
    /// Who asked for the command that runs now. One the shell runs by itself
    /// (the launcher, a hot corner) has an asker who never gives up.
    pub fn current() -> Self {
        CURRENT.with_borrow(|c| c.clone()).unwrap_or_default()
    }

    /// Runs `f`, which executes this one's command.
    pub fn asking<R>(&self, f: impl FnOnce() -> R) -> R {
        /// Puts the one before back, also when `f` panics.
        struct Back(Option<Asker>);
        impl Drop for Back {
            fn drop(&mut self) {
                CURRENT.set(self.0.take());
            }
        }
        let _back = Back(CURRENT.replace(Some(self.clone())));
        f()
    }

    /// The command begins; `false`: too late, it must not.
    pub fn begin(&self) -> bool {
        self.0.compare_exchange(WAITS, BEGUN, Ordering::AcqRel, Ordering::Acquire).unwrap_or_else(|state| state) != GAVE_UP
    }

    /// A command that hasn't begun doesn't any more. One that has goes on.
    pub fn give_up(&self) {
        let _ = self.0.compare_exchange(WAITS, GAVE_UP, Ordering::AcqRel, Ordering::Acquire);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_command_begins_or_is_given_up_and_never_both() {
        let in_time = Asker::default();
        assert!(in_time.begin());
        in_time.give_up();
        assert!(in_time.begin(), "a line of several commands goes on");

        let late = Asker::default();
        late.give_up();
        assert!(!late.begin());
    }

    #[test]
    fn the_asker_is_known_while_its_command_runs() {
        let (asker, inner) = (Asker::default(), Asker::default());
        asker.give_up();
        asker.asking(|| {
            inner.asking(|| assert!(Asker::current().begin()));
            assert!(!Asker::current().begin());
        });
        assert!(Asker::current().begin(), "nobody asked");
        let panicked = std::panic::catch_unwind(|| asker.asking(|| panic!("a handler")));
        assert!(panicked.is_err() && Asker::current().begin());
    }
}
