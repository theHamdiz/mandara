//! Offers a [`Blob`] on the clipboard: each paste is written from its file,
//! so nothing of it stays in memory for as long as it is copied (which may
//! be all day). It is also offered under a type of its own, by which the
//! history knows it and takes it as it is instead of having it sent.

use std::io;
use std::os::fd::OwnedFd;
use std::sync::atomic::{AtomicU64, Ordering};

use wayland_client::globals::GlobalList;
use wayland_client::{Proxy as _, event_created_child};
use wayland_protocols::ext::data_control::v1::client::{ext_data_control_device_v1, ext_data_control_manager_v1, ext_data_control_offer_v1, ext_data_control_source_v1};
use wayland_protocols_wlr::data_control::v1::client::{zwlr_data_control_device_v1, zwlr_data_control_manager_v1, zwlr_data_control_offer_v1, zwlr_data_control_source_v1};

use super::blob::Blob;
use super::*;
use crate::pipe::{self, Patience};

/// An app that takes nothing of a paste for this long won't any more.
const PASTE_STALL: Duration = Duration::from_secs(10);

/// The type a blob is also offered under, with its number.
const OWN: &str = "x-mandara-blob/";

/// The blob on the clipboard now, by its [`OWN`] type.
static OFFERED: Mutex<Option<(String, Arc<Blob>)>> = Mutex::new(None);

fn offered() -> std::sync::MutexGuard<'static, Option<(String, Arc<Blob>)>> {
    OFFERED.lock().unwrap_or_else(|e| e.into_inner())
}

/// Times a source of ours was asked for its [`OWN`] type.
static ASKED: AtomicU64 = AtomicU64::new(0);

/// What a source of ours says when asked for its [`OWN`] type: never the
/// same twice.
fn answer(mark: &str) -> String {
    format!("{mark} {}", ASKED.fetch_add(1, Ordering::SeqCst) + 1)
}

/// The blob these types belong to, when this shell offers it. Any app can
/// list the same types, so the offer is asked (`ask` reads one of its
/// types), and only a source of ours answers with a number given out since.
pub(super) fn own(types: &[&str], ask: impl FnOnce(&str) -> Option<Vec<u8>>) -> Option<Arc<Blob>> {
    let mark = types.iter().find(|t| t.starts_with(OWN))?;
    let blob = offered().as_ref().filter(|(own, _)| own == mark).map(|(_, blob)| blob.clone())?;
    let before = ASKED.load(Ordering::SeqCst);
    let said = ask(mark)?;
    let number: u64 = std::str::from_utf8(&said).ok()?.strip_prefix(mark)?.trim_start().parse().ok()?;
    (before < number && number <= ASKED.load(Ordering::SeqCst)).then_some(blob)
}

/// Takes the clipboard with `blob` as `types`, and serves it from a
/// background thread until another copy replaces it, unless it is no longer
/// `wanted` once everything is ready. Returns whether it was.
pub(super) fn serve(blob: Arc<Blob>, types: Vec<String>, wanted: Wanted) -> Result<bool, String> {
    static NEXT: AtomicU64 = AtomicU64::new(0);
    let mark = format!("{OWN}{:x}-{:x}", std::process::id(), NEXT.fetch_add(1, Ordering::Relaxed));
    let (tx, rx) = mpsc::channel();
    std::thread::Builder::new()
        .name("mandara-clipboard-serve".into())
        .spawn(move || {
            // Nothing to connect for when a newer copy is there already.
            if !wanted() {
                let _ = tx.send(Ok(false));
                return;
            }
            let own = (mark.clone(), blob.clone());
            let ready = move || {
                let wanted = wanted();
                if wanted {
                    // Before the watcher can hear of it.
                    *offered() = Some(own);
                }
                wanted
            };
            let served = Serving::start(blob, types, &mark, ready).map_err(|e| tf("Could not set the clipboard: {error}", &[("error", &e)]));
            match served {
                Ok(None) => {
                    let _ = tx.send(Ok(false));
                }
                Ok(Some(mut serving)) => {
                    let _ = tx.send(Ok(true));
                    if let Err(e) = serving.run() {
                        tracing::warn!("clipboard serve failed: {e}");
                    }
                }
                Err(e) => {
                    let _ = tx.send(Err(e));
                }
            }
            // Unless the next copy is offered already.
            let mut now = offered();
            if now.as_ref().is_some_and(|(own, _)| *own == mark) {
                *now = None;
            }
        })
        .map_err(|e| e.to_string())?;
    rx.recv().map_err(|_| t("The clipboard thread failed").to_string())?
}

struct Serving {
    queue: wayland_client::EventQueue<State>,
    state: State,
}

struct State {
    blob: Arc<Blob>,
    mark: String,
    /// Sources still offered (one per seat).
    sources: usize,
}

impl Serving {
    /// Takes the selection if everything is there and `ready` still agrees.
    fn start(blob: Arc<Blob>, types: Vec<String>, mark: &str, ready: impl FnOnce() -> bool) -> Result<Option<Self>, String> {
        let conn = Connection::connect_to_env().map_err(|e| e.to_string())?;
        let (globals, mut queue) = registry_queue_init::<State>(&conn).map_err(|e| e.to_string())?;
        let qh = queue.handle();
        let mut state = State { blob, mark: mark.to_string(), sources: 0 };
        let types: Vec<String> = types.into_iter().chain([mark.to_string()]).collect();
        if !ready() {
            return Ok(None);
        }
        for seat in seats(&globals, &qh) {
            if let Ok(manager) = globals.bind::<ext_data_control_manager_v1::ExtDataControlManagerV1, _, _>(&qh, 1..=1, ()) {
                let source = manager.create_data_source(&qh, ());
                types.iter().for_each(|t| source.offer(t.clone()));
                manager.get_data_device(&seat, &qh, ()).set_selection(Some(&source));
            } else {
                let manager = globals.bind::<zwlr_data_control_manager_v1::ZwlrDataControlManagerV1, _, _>(&qh, 1..=2, ()).map_err(|e| e.to_string())?;
                let source = manager.create_data_source(&qh, ());
                types.iter().for_each(|t| source.offer(t.clone()));
                manager.get_data_device(&seat, &qh, ()).set_selection(Some(&source));
            }
            state.sources += 1;
        }
        if state.sources == 0 {
            return Err("no seat".into());
        }
        // The selection is taken (or refused) before anybody is told.
        queue.roundtrip(&mut state).map_err(|e| e.to_string())?;
        Ok(Some(Self { queue, state }))
    }

    fn run(&mut self) -> Result<(), String> {
        while self.state.sources > 0 {
            self.queue.blocking_dispatch(&mut self.state).map_err(|e| e.to_string())?;
        }
        Ok(())
    }
}

fn seats(globals: &GlobalList, qh: &QueueHandle<State>) -> Vec<wl_seat::WlSeat> {
    let found: Vec<_> = globals.contents().with_list(|list| list.iter().filter(|g| g.interface == wl_seat::WlSeat::interface().name).map(|g| (g.name, g.version)).collect());
    found.into_iter().map(|(name, version)| globals.registry().bind(name, version.min(1), qh, ())).collect()
}

impl State {
    /// One paste, on a thread of its own: a slow app holds up neither the
    /// others' pastes nor the end of this offer. One that stops reading
    /// early got what it wanted.
    fn send(&self, mime: &str, fd: OwnedFd) {
        let answer = (mime == self.mark).then(|| answer(&self.mark));
        let blob = self.blob.clone();
        let paste = move || {
            let sent = match &answer {
                Some(answer) => pipe::feed(&fd, &mut answer.as_bytes(), Patience::Between(PASTE_STALL)),
                None => pipe::feed(&fd, &mut blob.reader(), Patience::Between(PASTE_STALL)),
            };
            if let Err(e) = sent
                && e.kind() != io::ErrorKind::BrokenPipe
            {
                tracing::warn!("clipboard: pasting failed: {e}");
            }
        };
        if let Err(e) = std::thread::Builder::new().name("mandara-clipboard-paste".into()).spawn(paste) {
            tracing::warn!("clipboard: pasting failed: {e}");
        }
    }
}

impl Dispatch<wl_registry::WlRegistry, GlobalListContents> for State {
    fn event(_: &mut Self, _: &wl_registry::WlRegistry, _: wl_registry::Event, _: &GlobalListContents, _: &Connection, _: &QueueHandle<Self>) {}
}

impl Dispatch<wl_seat::WlSeat, ()> for State {
    fn event(_: &mut Self, _: &wl_seat::WlSeat, _: wl_seat::Event, _: &(), _: &Connection, _: &QueueHandle<Self>) {}
}

/// The two protocols are the same one under two names.
macro_rules! data_control {
    ($manager:ident::$Manager:ident, $device:ident::$Device:ident, $offer:ident::$Offer:ident, $source:ident::$Source:ident) => {
        impl Dispatch<$manager::$Manager, ()> for State {
            fn event(_: &mut Self, _: &$manager::$Manager, _: $manager::Event, _: &(), _: &Connection, _: &QueueHandle<Self>) {}
        }

        impl Dispatch<$device::$Device, ()> for State {
            fn event(_: &mut Self, _: &$device::$Device, event: $device::Event, _: &(), _: &Connection, _: &QueueHandle<Self>) {
                // Others' copies aren't this thread's business.
                if let $device::Event::DataOffer { id } = event {
                    id.destroy();
                }
            }

            event_created_child!(State, $device::$Device, [
                $device::EVT_DATA_OFFER_OPCODE => ($offer::$Offer, ()),
            ]);
        }

        impl Dispatch<$offer::$Offer, ()> for State {
            fn event(_: &mut Self, _: &$offer::$Offer, _: $offer::Event, _: &(), _: &Connection, _: &QueueHandle<Self>) {}
        }

        impl Dispatch<$source::$Source, ()> for State {
            fn event(state: &mut Self, source: &$source::$Source, event: $source::Event, _: &(), _: &Connection, _: &QueueHandle<Self>) {
                match event {
                    $source::Event::Send { mime_type, fd } => state.send(&mime_type, fd),
                    $source::Event::Cancelled => {
                        source.destroy();
                        state.sources = state.sources.saturating_sub(1);
                    }
                    _ => {}
                }
            }
        }
    };
}

data_control!(
    ext_data_control_manager_v1::ExtDataControlManagerV1,
    ext_data_control_device_v1::ExtDataControlDeviceV1,
    ext_data_control_offer_v1::ExtDataControlOfferV1,
    ext_data_control_source_v1::ExtDataControlSourceV1
);
data_control!(
    zwlr_data_control_manager_v1::ZwlrDataControlManagerV1,
    zwlr_data_control_device_v1::ZwlrDataControlDeviceV1,
    zwlr_data_control_offer_v1::ZwlrDataControlOfferV1,
    zwlr_data_control_source_v1::ZwlrDataControlSourceV1
);

#[cfg(test)]
mod tests {
    use super::*;

    /// Only the shell's own offer, and only the one on the clipboard now, is
    /// taken as it is.
    #[test]
    fn an_offer_is_known_by_its_mark() {
        *offered() = Some((format!("{OWN}1-2"), Arc::new(Blob::of(b"png").unwrap())));
        let ours = |mark: &str| Some(answer(mark).into_bytes());
        assert_eq!(own(&["image/png", "x-mandara-blob/1-2"], ours).unwrap().len(), 3);
        assert!(own(&["image/png", "x-mandara-blob/1-1"], ours).is_none(), "an earlier one");
        assert!(own(&["image/png"], ours).is_none(), "another app's");
        // Another app's that lists our type too: it can only repeat what a
        // source of ours said before, or make something up.
        let heard = answer("x-mandara-blob/1-2");
        assert!(own(&["x-mandara-blob/1-2"], |_| Some(heard.into_bytes())).is_none(), "an old answer");
        for made_up in ["", "png", "x-mandara-blob/1-2", "x-mandara-blob/1-2 99999", "99999"] {
            assert!(own(&["x-mandara-blob/1-2"], |_| Some(made_up.into())).is_none(), "{made_up:?}");
        }
        assert!(own(&["x-mandara-blob/1-2"], |_| None).is_none(), "no answer");
        *offered() = None;
        assert!(own(&["x-mandara-blob/1-2"], ours).is_none());
    }
}
