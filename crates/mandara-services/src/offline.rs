//! Offline mode (`general.offline`): one switch every network request of
//! Mandara's own checks first — weather, lyrics, album art, Wallhaven, the
//! plugin marketplace, public IP / speed test, update news, model and font
//! downloads.
//!
//! The process that owns the config (shell, Studio) calls [`set`] whenever
//! it changes. Anything else (a CLI one-shot) reads `config.toml` once on
//! first use.

use std::sync::atomic::{AtomicU8, Ordering};
use std::time::SystemTime;

use parking_lot::Mutex;

/// Not told by the config owner: follow `config.toml` on disk.
const FOLLOW_FILE: u8 = 0;
const ONLINE: u8 = 1;
const OFFLINE: u8 = 2;

static STATE: AtomicU8 = AtomicU8::new(FOLLOW_FILE);
/// `config.toml`'s modification time and its `general.offline` when last read.
static FILE: Mutex<Option<(Option<SystemTime>, bool)>> = Mutex::new(None);

/// Follows `general.offline` (the process that owns the config calls this).
pub fn set(offline: bool) {
    let next = if offline { OFFLINE } else { ONLINE };
    if STATE.swap(next, Ordering::Relaxed) != next {
        tracing::info!("offline mode {}", if offline { "on" } else { "off" });
    }
}

/// `general.offline` from `config.toml`, re-read only when the file changed
/// (a `stat` per request otherwise).
fn from_file() -> bool {
    let path = mandara_config::paths::config_file();
    let mtime = std::fs::metadata(&path).and_then(|m| m.modified()).ok();
    let mut cache = FILE.lock();
    if let Some((seen, value)) = *cache
        && seen == mtime
    {
        return value;
    }
    // A value elsewhere in the file this version can't read doesn't hide this one.
    let value = std::fs::read_to_string(&path).ok().and_then(|text| mandara_config::salvage::salvage(&text, None).ok()).is_some_and(|read| read.config.general.offline);
    *cache = Some((mtime, value));
    value
}

/// Whether offline mode is on.
pub fn is_offline() -> bool {
    match STATE.load(Ordering::Relaxed) {
        FOLLOW_FILE => from_file(),
        state => state == OFFLINE,
    }
}

/// The error every blocked request reports.
pub fn blocked() -> String {
    mandara_i18n::t("Offline mode is on (Studio → Privacy)").into()
}

/// `Err` while offline: call before any network request.
pub fn check() -> Result<(), String> {
    if is_offline() { Err(blocked()) } else { Ok(()) }
}

// Loopback fixtures must neither read the owner's config nor race the offline
// switch test. This gate and state override do not exist in a shipped build.
// Any number of fixtures run together: they all want the switch off. The
// switch test waits until none is left and holds new ones up meanwhile.
#[cfg(test)]
static TEST_GATE: Mutex<Fixtures> = Mutex::new(Fixtures { running: 0, previous: FOLLOW_FILE });
#[cfg(test)]
static LAST_FIXTURE_GONE: parking_lot::Condvar = parking_lot::Condvar::new();

#[cfg(test)]
struct Fixtures {
    running: usize,
    /// The state the first one found.
    previous: u8,
}

#[cfg(test)]
pub(crate) struct OnlineFixture(());

#[cfg(test)]
pub(crate) fn online_fixture() -> OnlineFixture {
    let mut gate = TEST_GATE.lock();
    if gate.running == 0 {
        gate.previous = STATE.swap(ONLINE, Ordering::Relaxed);
    }
    gate.running += 1;
    OnlineFixture(())
}

/// How many fixtures keep the switch off.
#[cfg(test)]
pub(crate) fn fixtures() -> usize {
    TEST_GATE.lock().running
}

#[cfg(test)]
impl Drop for OnlineFixture {
    fn drop(&mut self) {
        let mut gate = TEST_GATE.lock();
        gate.running -= 1;
        if gate.running == 0 {
            STATE.store(gate.previous, Ordering::Relaxed);
            LAST_FIXTURE_GONE.notify_all();
        }
    }
}

/// Holds the switch for a test that turns it: no fixture runs meanwhile.
#[cfg(test)]
pub(crate) struct Switching {
    previous: u8,
    _alone: parking_lot::MutexGuard<'static, Fixtures>,
}

/// The switch, off, once no fixture needs it any more.
#[cfg(test)]
pub(crate) fn switching() -> Switching {
    let mut gate = TEST_GATE.lock();
    LAST_FIXTURE_GONE.wait_while(&mut gate, |gate| gate.running > 0);
    Switching { previous: STATE.swap(ONLINE, Ordering::Relaxed), _alone: gate }
}

#[cfg(test)]
impl Drop for Switching {
    fn drop(&mut self) {
        STATE.store(self.previous, Ordering::Relaxed);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn switch_blocks_requests() {
        let _switch = switching();
        set(true);
        assert!(is_offline());
        assert!(check().is_err());
        // Every lookup Studio and the shell offer stays off the network.
        assert_eq!(crate::location::search("Alexandria", "en").unwrap_err(), blocked());
        assert_eq!(crate::location::locate_by_ip().unwrap_err(), blocked());
        assert_eq!(crate::marketplace::search("mandara").map(|_| ()).unwrap_err(), blocked());
        set(false);
        assert!(check().is_ok());
    }

    /// A test with a server of its own must not wait for the slow ones of
    /// other tests.
    #[test]
    fn fixtures_do_not_wait_for_each_other() {
        let _one = online_fixture();
        let (done, waited) = std::sync::mpsc::channel();
        std::thread::spawn(move || {
            drop(online_fixture());
            let _ = done.send(());
        });
        assert!(waited.recv_timeout(std::time::Duration::from_secs(20)).is_ok(), "waited for the other one");
        assert!(!is_offline());
    }
}
