//! Mandara's own icon set: Colloid, from the pinned [`catalog`]. It is set
//! up once per computer account (`[appearance] icons_offered`): by the
//! installer, or by the shell's first start with a version that has it.
//! After that the choice is yours; Studio → Maintenance says when it is
//! missing and installs it on request.

use std::path::PathBuf;
use std::sync::atomic::AtomicBool;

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

/// Records that the set was offered and, where Mandara has no icon theme of
/// your choosing, uses it; `true` when Mandara's icons changed.
pub fn settle(cfg: &mut ShellConfig) -> bool {
    cfg.appearance.icons_offered = true;
    let unset = cfg.appearance.icon_theme.as_deref().is_none_or(|theme| theme.trim().is_empty());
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
    let mut store = ConfigStore::open_default().map_err(|e| format!("{e:#}"))?;
    let appearance = store.get().appearance.clone();
    if appearance.icons_offered {
        return Ok(Outcome::Before);
    }
    let yours = appearance.icon_theme.is_some_and(|theme| !theme.trim().is_empty());
    if !yours {
        ensure(progress, cancel)?;
    }
    store.update(|cfg| {
        settle(cfg);
    });
    store.flush().map_err(|e| format!("{e:#}"))?;
    Ok(if yours { Outcome::Yours } else { Outcome::InUse })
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
}
