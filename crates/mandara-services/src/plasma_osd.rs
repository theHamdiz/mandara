//! Plasma shows its own volume and brightness pills next to Mandara's.
//! `osd.hide_plasma` turns Plasma's off through Plasma's own setting
//! (`[OSD] Enabled` in `plasmarc`), one key, with what was there before kept
//! and put back.

use std::collections::{BTreeMap, HashMap};

use anyhow::Result;

use crate::app_themes::{
    paths::Locations,
    preferences::{self, Sections},
};

/// Who owns the change in the record of settings to put back.
const OWNER: &str = "plasma-osd";
const FILE: &str = "plasmarc";
const GROUP: &str = "OSD";
const KEY: &str = "Enabled";
const OFF: &str = "false";

/// Makes Plasma's pills match `hide`, and tells a running Plasma. Blocks.
pub fn sync(hide: bool) -> Result<()> {
    sync_at(hide, &Locations::current()?, || crate::runtime::block_on(notify()).map_err(Into::into))
}

fn sync_at(hide: bool, locations: &Locations, notify: impl FnOnce() -> Result<()>) -> Result<()> {
    let _lock = locations.lock()?;
    if !hide {
        // Nothing of ours there: Plasma has nothing to hear.
        return preferences::undo_then(OWNER, locations, |_| notify()).map(drop);
    }
    let path = locations.config.join(FILE);
    if preferences::manages(OWNER, &path, locations)? {
        return Ok(());
    }
    let keys: Sections = BTreeMap::from([(GROUP.into(), BTreeMap::from([(KEY.into(), OFF.into())]))]);
    preferences::set(OWNER, &path, &keys, locations)?;
    notify()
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
        for before in ["", "[Theme]\nname=default\n", "[OSD]\nEnabled=true\nkbdLayoutChangedEnabled=false\n\n[Theme]\nname=default\n"] {
            std::fs::write(&file, before).unwrap();
            sync_at(false, &at, || panic!("nothing changed")).unwrap();
            assert_eq!(read(), before);
            let told = std::cell::Cell::new(0);
            let hear = || {
                told.set(told.get() + 1);
                Ok(())
            };
            sync_at(true, &at, hear).unwrap();
            assert!(has("[OSD]") && has("Enabled=false"), "{}", read());
            assert_eq!(read().contains("name=default"), before.contains("name=default"));
            sync_at(true, &at, || panic!("already done")).unwrap();
            sync_at(false, &at, hear).unwrap();
            assert_eq!(told.get(), 2);
            assert!(!has("Enabled=false"), "{}", read());
            assert_eq!(has("Enabled=true"), before.contains("Enabled=true"));
            assert_eq!(read().contains("name=default"), before.contains("name=default"));
        }
        // Turned back on in Plasma's own settings meanwhile: that stays.
        sync_at(true, &at, || Ok(())).unwrap();
        std::fs::write(&file, "[OSD]\nEnabled=true\n").unwrap();
        sync_at(false, &at, || Ok(())).unwrap();
        assert_eq!(read(), "[OSD]\nEnabled=true\n");
    }

    #[test]
    fn plasma_hears_the_group_and_its_keys() {
        assert_eq!(<HashMap<&str, Vec<&[u8]>> as zbus::zvariant::Type>::SIGNATURE.to_string(), "a{saay}");
    }
}
