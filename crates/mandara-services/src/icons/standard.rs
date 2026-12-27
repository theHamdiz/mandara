//! Mandara's own icon set: Colloid, from the pinned [`catalog`]. It is set
//! up once per computer account (`[appearance] icons_offered`): by the
//! installer, or by the shell's first start with a version that has it.
//! After that the choice is yours; Studio → Maintenance says when it is
//! missing and installs it on request.

use std::path::{Path, PathBuf};
use std::sync::atomic::AtomicBool;

use mandara_config::store::{edit_file, replace_file};
use mandara_config::{ConfigStore, ShellConfig};

use super::catalog::{self, IconTheme, IconVariant};
use super::install::{self, Env, Progress};

/// The set's catalog id.
const ID: &str = "colloid";

/// The set and its variant.
fn entry() -> Result<(&'static IconTheme, &'static IconVariant), String> {
    catalog::resolve(ID).ok_or_else(|| format!("{ID} isn't in the icon catalog"))
}

/// The theme name apps are told, which is also what people know it by.
pub fn name() -> &'static str {
    entry().map_or("Colloid", |(_, variant)| variant.theme)
}

/// Whether it is installed in one of `roots`, by Mandara, by you or by a
/// package.
pub fn installed_in(roots: &[PathBuf]) -> bool {
    super::theme_dir(name(), roots).is_some()
}

/// [`installed_in`] this account's icon folders.
pub fn installed() -> bool {
    installed_in(&mandara_config::input::icon_dirs())
}

/// Installs it unless it is there already; `true` when it was downloaded.
pub fn ensure(progress: &dyn Fn(Progress), cancel: &AtomicBool) -> Result<bool, String> {
    if installed() {
        return Ok(false);
    }
    let (theme, variant) = entry()?;
    install::install(theme, variant, &Env::current(), progress, cancel).map(|_| true)
}

/// Whether `cfg` names an icon theme of your choosing.
fn chosen(cfg: &ShellConfig) -> bool {
    cfg.appearance.icon_theme.as_deref().is_some_and(|theme| !theme.trim().is_empty())
}

/// Records that the set was offered and, where Mandara has no icon theme of
/// your choosing, uses it; `true` when Mandara's icons changed.
pub fn settle(cfg: &mut ShellConfig) -> bool {
    cfg.appearance.icons_offered = true;
    let unset = !chosen(cfg);
    if unset {
        cfg.appearance.icon_theme = Some(name().into());
    }
    unset
}

/// What [`set_up`] did.
#[derive(Copy, Clone, Debug, PartialEq, Eq)]
pub enum Outcome {
    /// Offered before: nothing was touched.
    Before,
    /// You had chosen an icon theme: it stays, and nothing was downloaded.
    Yours,
    /// Mandara's icons are now this set.
    InUse,
}

/// The set-up the installer runs, once per account: installs the set where
/// it is missing and uses it, unless you chose an icon theme yourself.
pub fn set_up(progress: &dyn Fn(Progress), cancel: &AtomicBool) -> Result<Outcome, String> {
    set_up_in(&mandara_config::paths::config_file(), || ensure(progress, cancel).map(|_| ()))
}

/// [`set_up`] for the settings in `file`. Each look at them is under the
/// file's lock, so an icon theme or an opt-out saved during the download,
/// or right before this saves, stays.
fn set_up_in(file: &Path, mut install: impl FnMut() -> Result<(), String>) -> Result<Outcome, String> {
    let mut installed = false;
    if !file.exists() {
        install()?;
        installed = true;
        // A new account has no settings yet, unless it got them meanwhile.
        if !file.exists() {
            replace_file(file, &ShellConfig::default()).map_err(|e| format!("{e:#}"))?;
        }
    }
    loop {
        let settled = edit_file(file, |cfg| {
            if cfg.appearance.icons_offered {
                Err(Some(Outcome::Before))
            } else if !installed && !chosen(cfg) {
                Err(None)
            } else {
                Ok(if settle(cfg) { Outcome::InUse } else { Outcome::Yours })
            }
        });
        match settled.map_err(|e| format!("{e:#}"))? {
            Ok(edited) => return Ok(edited.out),
            Err(Some(before)) => return Ok(before),
            Err(None) => install()?,
        }
        installed = true;
    }
}

/// Records that you don't want it: the shell won't install it by itself.
pub fn skip() -> Result<(), String> {
    let mut store = ConfigStore::open_default().map_err(|e| format!("{e:#}"))?;
    store.update(|cfg| cfg.appearance.icons_offered = true);
    store.flush().map_err(|e| format!("{e:#}"))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_set_is_in_the_catalog_and_found_where_a_package_put_it() {
        assert_eq!(entry().unwrap().1.theme, "Colloid");
        let (mine, system) = (tempfile::tempdir().unwrap(), tempfile::tempdir().unwrap());
        let roots = [mine.path().to_path_buf(), system.path().to_path_buf()];
        assert!(!installed_in(&roots));
        super::super::tests::make_theme(system.path(), "Colloid", "[Icon Theme]\nName=Colloid\nDirectories=apps/scalable\n\n[apps/scalable]\nSize=48\nContext=Applications\nType=Scalable\n", &["apps/scalable/firefox.svg"]);
        assert!(installed_in(&roots));
    }

    #[test]
    fn a_choice_of_yours_is_never_replaced() {
        let mut cfg = ShellConfig::default();
        assert!(!cfg.appearance.icons_offered);
        assert!(settle(&mut cfg));
        assert_eq!(cfg.appearance.icon_theme.as_deref(), Some("Colloid"));
        cfg.appearance.icon_theme = Some("Papirus".into());
        cfg.appearance.icons_offered = false;
        assert!(!settle(&mut cfg));
        assert_eq!(cfg.appearance.icon_theme.as_deref(), Some("Papirus"));
        assert!(cfg.appearance.icons_offered);
    }

    #[test]
    fn a_choice_saved_during_the_download_stays() {
        let dir = tempfile::tempdir().unwrap();
        let save = |file: &Path, edit: &dyn Fn(&mut ShellConfig)| {
            let mut store = ConfigStore::open(file).unwrap();
            store.update(|cfg| edit(cfg));
            store.flush().unwrap();
        };
        let appearance = |file: &Path| ConfigStore::open(file).unwrap().get().appearance.clone();

        let file = dir.path().join("theme.toml");
        let outcome = set_up_in(&file, || {
            save(&file, &|cfg| cfg.appearance.icon_theme = Some("Papirus".into()));
            Ok(())
        });
        assert_eq!(outcome, Ok(Outcome::Yours));
        assert_eq!(appearance(&file).icon_theme.as_deref(), Some("Papirus"));
        assert!(appearance(&file).icons_offered);

        let file = dir.path().join("skipped.toml");
        let outcome = set_up_in(&file, || {
            save(&file, &|cfg| cfg.appearance.icons_offered = true);
            Ok(())
        });
        assert_eq!(outcome, Ok(Outcome::Before));
        assert_eq!(appearance(&file).icon_theme, None);

        // Cleared during the look at it: nothing is used that isn't there.
        let file = dir.path().join("cleared.toml");
        save(&file, &|cfg| cfg.appearance.icon_theme = Some(" ".into()));
        assert!(set_up_in(&file, || Err("offline".into())).is_err());
        assert_eq!(appearance(&file).icon_theme.as_deref(), Some(" "));

        let file = dir.path().join("new.toml");
        assert!(set_up_in(&file, || Err("offline".into())).is_err());
        assert!(!file.exists() && !appearance(&file).icons_offered, "tried again later");
        assert_eq!(set_up_in(&file, || Ok(())), Ok(Outcome::InUse));
        // A theme of your own: nothing is downloaded.
        let yours = dir.path().join("yours.toml");
        save(&yours, &|cfg| cfg.appearance.icon_theme = Some("Papirus".into()));
        assert_eq!(set_up_in(&yours, || unreachable!()), Ok(Outcome::Yours));
        assert_eq!(set_up_in(&file, || unreachable!()), Ok(Outcome::Before));
    }
}
