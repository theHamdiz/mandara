//! A process told to end while a display change is on trial undoes it first.
//! Nothing listens until there is one: before that, a signal ends the
//! process by itself, as ever.

use std::sync::Once;
use std::time::Duration;

use async_signal::{Signal, Signals};
use futures::StreamExt as _;
use futures::future::select;

/// The shell's supervisor kills it two seconds later. What isn't undone by
/// then is left on disk for the next shell.
const UNDO_WITHIN: Duration = Duration::from_secs(6);

/// From now on, `SIGTERM`, `SIGINT` and `SIGHUP` undo a change on trial
/// before they end this process.
pub(super) fn undo_when_told_to_end() {
    static ONCE: Once = Once::new();
    ONCE.call_once(|| match Signals::new([Signal::Term, Signal::Int, Signal::Hup]) {
        Ok(signals) => crate::runtime::spawn("display-farewell", farewell(signals)),
        Err(error) => tracing::warn!("displays: a signal will end this process at once: {error}"),
    });
}

async fn farewell(mut signals: Signals) {
    let Some(Ok(signal)) = signals.next().await else { return };
    tracing::info!("displays: told to end; undoing what is on trial");
    // Asked again, it doesn't wait.
    let too_long = std::pin::pin!(crate::runtime::sleep(UNDO_WITHIN));
    let enough = select(too_long, signals.next());
    select(super::finish(), std::pin::pin!(enough)).await;
    end_by(signal);
}

/// Ends the process as `signal` does by itself, which whoever sent it sees.
fn end_by(signal: Signal) {
    let number = match signal {
        Signal::Int => libc::SIGINT,
        Signal::Hup => libc::SIGHUP,
        _ => libc::SIGTERM,
    };
    // SAFETY: plain signal(2) and kill(2) on this process.
    unsafe {
        libc::signal(number, libc::SIG_DFL);
        libc::kill(libc::getpid(), number);
    }
}
