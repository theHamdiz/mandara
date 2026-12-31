//! Plasma shows its own volume and brightness pills next to Mandara's.
//! `osd.hide_plasma` turns Plasma's off through Plasma's own setting
//! (`[OSD] Enabled` in `plasmarc`), one key, with what was there before kept
//! and put back.

use std::collections::{BTreeMap, HashMap};
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, Ordering};

use anyhow::Result;

use crate::app_themes::{
    paths::Locations,
    preferences::{self, Sections},
};
use crate::icons::apply::ini_get;

/// Who owns the change in the record of settings to put back.
const OWNER: &str = "plasma-osd";
const FILE: &str = "plasmarc";
const GROUP: &str = "OSD";
const KEY: &str = "Enabled";
const OFF: &str = "false";

/// Whether a running Plasma has heard, from this process, that its pills
/// are off. The record of the setting survives a restart or a message that
/// didn't get through, so it can't tell.
static HEARD: AtomicBool = AtomicBool::new(false);

/// Makes Plasma's pills match `hide`, and tells a running Plasma. Blocks.
pub fn sync(hide: bool) -> Result<()> {
    sync_at(hide, &Locations::current()?, &HEARD, tell)
}

/// Plasma's pills are off and the record that would say whether Mandara
/// did that can't be read.
#[derive(Debug, PartialEq, Eq)]
pub struct Unsure {
    pub record: PathBuf,
    pub file: PathBuf,
}

/// Gives Plasma its pills back for good (an uninstall). Plasma not being
/// there to hear it is fine: it reads the setting when it starts. Blocks.
pub fn restore() -> Result<Option<Unsure>> {
    restore_at(&Locations::current()?, tell)
}

fn restore_at(locations: &Locations, tell: impl FnOnce() -> Result<()>) -> Result<Option<Unsure>> {
    let file = locations.config.join(FILE);
    if let Err(err) = preferences::manages(OWNER, &file, locations) {
        // No second try would read it: the user is told what to look at,
        // unless the pills are on anyway.
        tracing::warn!("the record of changed settings: {err:#}");
        let off = std::fs::read_to_string(&file).is_ok_and(|text| ini_get(&text, GROUP, KEY).as_deref() == Some(OFF));
        return Ok(off.then(|| Unsure { record: preferences::record_path(locations), file }));
    }
    sync_at(false, locations, &HEARD, || {
        tell().unwrap_or_else(|err| tracing::info!("Plasma did not hear about its pills: {err:#}"));
        Ok(())
    })?;
    Ok(None)
}

fn tell() -> Result<()> {
    crate::runtime::block_on(notify()).map_err(Into::into)
}

fn sync_at(hide: bool, locations: &Locations, heard: &AtomicBool, notify: impl FnOnce() -> Result<()>) -> Result<()> {
    let _lock = locations.lock()?;
    if !hide {
        // Nothing of ours there: Plasma has nothing to hear.
        heard.store(false, Ordering::Relaxed);
        return preferences::undo_then(OWNER, locations, |_| notify()).map(drop);
    }
    let path = locations.config.join(FILE);
    // Set once and then left alone: turned back on in Plasma's own settings,
    // that stays. Only the message is sent again until it got through.
    if !preferences::manages(OWNER, &path, locations)? {
        heard.store(false, Ordering::Relaxed);
        let keys: Sections = BTreeMap::from([(GROUP.into(), BTreeMap::from([(KEY.into(), OFF.into())]))]);
        preferences::set(OWNER, &path, &keys, locations)?;
    }
    if !heard.load(Ordering::Relaxed) {
        notify()?;
        heard.store(true, Ordering::Relaxed);
    }
    Ok(())
}

/// Plasma reads the changed key again (KConfigWatcher's own signal).
async fn notify() -> zbus::Result<()> {
    let changed: HashMap<&str, Vec<&[u8]>> = HashMap::from([(GROUP, vec![KEY.as_bytes()])]);
    crate::runtime::session().await?.emit_signal(None::<&str>, format!("/{FILE}"), "org.kde.kconfig.notify", "ConfigChanged", &changed).await
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn plasmas_setting_is_changed_alone_and_put_back() {
        let root = tempfile::tempdir().unwrap();
        let dir = |name: &str| root.path().join(name);
        let at = Locations { home: root.path().into(), config: dir("config"), data: dir("data"), cache: dir("cache"), state: dir("state") };
        std::fs::create_dir_all(&at.config).unwrap();
        let file = at.config.join(FILE);
        let read = || std::fs::read_to_string(&file).unwrap_or_default();
        let has = |line: &str| read().lines().any(|l| l == line);
        let heard = AtomicBool::new(false);
        for before in ["", "[Theme]\nname=default\n", "[OSD]\nEnabled=true\nkbdLayoutChangedEnabled=false\n\n[Theme]\nname=default\n"] {
            std::fs::write(&file, before).unwrap();
            sync_at(false, &at, &heard, || panic!("nothing changed")).unwrap();
            assert_eq!(read(), before);
            let told = std::cell::Cell::new(0);
            let hear = || {
                told.set(told.get() + 1);
                Ok(())
            };
            sync_at(true, &at, &heard, hear).unwrap();
            assert!(has("[OSD]") && has("Enabled=false"), "{}", read());
            assert_eq!(read().contains("name=default"), before.contains("name=default"));
            sync_at(true, &at, &heard, || panic!("already done")).unwrap();
            sync_at(false, &at, &heard, hear).unwrap();
            assert_eq!(told.get(), 2);
            assert!(!has("Enabled=false"), "{}", read());
            assert_eq!(has("Enabled=true"), before.contains("Enabled=true"));
            assert_eq!(read().contains("name=default"), before.contains("name=default"));
        }
        // Turned back on in Plasma's own settings meanwhile: that stays.
        sync_at(true, &at, &heard, || Ok(())).unwrap();
        std::fs::write(&file, "[OSD]\nEnabled=true\n").unwrap();
        sync_at(false, &at, &heard, || Ok(())).unwrap();
        assert_eq!(read(), "[OSD]\nEnabled=true\n");
        // A message that didn't get through is sent again, after a restart
        // too, and changes nothing in the file a second time.
        assert!(sync_at(true, &at, &heard, || anyhow::bail!("no session bus")).is_err());
        assert!(has("Enabled=false") && !heard.load(Ordering::Relaxed));
        std::fs::write(&file, "[OSD]\nEnabled=true\n").unwrap();
        let told = std::cell::Cell::new(0);
        for _ in 0..2 {
            sync_at(true, &at, &heard, || {
                told.set(told.get() + 1);
                Ok(())
            })
            .unwrap();
        }
        assert_eq!(told.get(), 1);
        assert_eq!(read(), "[OSD]\nEnabled=true\n");
    }

    #[test]
    fn a_record_that_cant_be_read_doesnt_block_an_uninstall() {
        let root = tempfile::tempdir().unwrap();
        let dir = |name: &str| root.path().join(name);
        let at = Locations { home: root.path().into(), config: dir("config"), data: dir("data"), cache: dir("cache"), state: dir("state") };
        let (file, record) = (at.config.join(FILE), preferences::record_path(&at));
        std::fs::create_dir_all(record.parent().unwrap()).unwrap();
        // Ours, and Plasma isn't there to hear it: given back all the same.
        sync_at(true, &at, &AtomicBool::new(false), || Ok(())).unwrap();
        assert_eq!(restore_at(&at, || anyhow::bail!("no session bus")).unwrap(), None);
        assert!(!std::fs::read_to_string(&file).unwrap_or_default().contains("Enabled=false"));
        // Unreadable: only pills that are off are worth a word.
        std::fs::write(&record, "{ not json").unwrap();
        for (now, unsure) in [("", false), ("[OSD]\nEnabled=true\n", false), ("[OSD]\nEnabled=false\n", true)] {
            std::fs::write(&file, now).unwrap();
            let found = restore_at(&at, || panic!("nothing changed")).unwrap();
            assert_eq!(found, unsure.then(|| Unsure { record: record.clone(), file: file.clone() }));
            assert_eq!(std::fs::read_to_string(&file).unwrap(), now);
        }
    }

    #[test]
    fn plasma_hears_the_group_and_its_keys() {
        assert_eq!(<HashMap<&str, Vec<&[u8]>> as zbus::zvariant::Type>::SIGNATURE.to_string(), "a{saay}");
    }
}
