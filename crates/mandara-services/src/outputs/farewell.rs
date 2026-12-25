//! A process told to end while a display change is on trial undoes it first.
//! Nothing listens until there is one: before that, a signal ends the
//! process by itself, as ever.

use std::sync::Once;

use async_signal::{Signal, Signals};
use futures::{Stream, StreamExt as _};

/// From now on, `SIGTERM`, `SIGINT` and `SIGHUP` undo a change on trial
/// before they end this process.
pub(super) fn undo_when_told_to_end() {
    static ONCE: Once = Once::new();
    ONCE.call_once(|| match Signals::new([Signal::Term, Signal::Int, Signal::Hup]) {
        Ok(signals) => crate::runtime::spawn("display-farewell", async {
            if let Some(signal) = undone(signals.filter_map(|signal| std::future::ready(signal.ok())), super::finish()).await {
                end_by(signal);
            }
        }),
        Err(error) => tracing::warn!("displays: a signal will end this process at once: {error}"),
    });
}

/// The first of `signals`, once `undo` is done. More of them change nothing:
/// a stop often reaches the shell twice, by itself and from its supervisor,
/// which also ends one that takes too long.
async fn undone(signals: impl Stream<Item = Signal>, undo: impl Future<Output = ()>) -> Option<Signal> {
    // Listened to until the end: one that isn't would end the process.
    let mut signals = std::pin::pin!(signals);
    let signal = signals.next().await?;
    tracing::info!("displays: told to end; undoing what is on trial");
    undo.await;
    Some(signal)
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

#[cfg(test)]
mod tests {
    use super::*;
    use futures::FutureExt as _;

    #[test]
    fn a_second_signal_does_not_cut_the_undoing_short() {
        let (undone_now, undo) = futures::channel::oneshot::channel::<()>();
        let signals = futures::stream::iter([Signal::Int, Signal::Term, Signal::Hup]);
        let mut end = Box::pin(undone(signals, undo.map(|_| ())));
        assert_eq!((&mut end).now_or_never(), None, "still undoing");
        undone_now.send(()).unwrap();
        assert_eq!(end.now_or_never(), Some(Some(Signal::Int)));
    }
}
