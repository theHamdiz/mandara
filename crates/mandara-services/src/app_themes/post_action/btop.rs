//! Select Mandara's theme in btop's own config, leaving its other settings
//! alone.

use super::{Action, Context};
use crate::app_themes::preferences;
use anyhow::{Result, ensure};
use std::collections::BTreeMap;

/// btop's setting that names a theme file without its extension.
const KEY: &str = "color_theme";
/// btop quotes its text values.
const VALUE: &str = "\"mandara\"";

pub(super) struct Btop;

impl Action for Btop {
    /// `…/btop/themes/mandara.theme` → `color_theme` in `…/btop/btop.conf`,
    /// once: a theme you pick in btop afterwards stays, and switching the
    /// template off brings back the one from before.
    fn apply(&self, context: &Context<'_>) -> Result<()> {
        let dir = context.locations.config.join("btop");
        ensure!(context.output == dir.join("themes/mandara.theme"), "btop theme must live under the reviewed configuration root");
        let conf = dir.join("btop.conf");
        if preferences::manages(context.owner, &conf, context.locations)? {
            return Ok(());
        }
        // btop.conf has no sections.
        let keys = BTreeMap::from([(String::new(), BTreeMap::from([(KEY.to_string(), VALUE.to_string())]))]);
        preferences::set(context.owner, &conf, &keys, context.locations)
    }
}

#[cfg(test)]
mod tests {
    use crate::app_themes::{paths::Locations, post_action};
    use std::path::{Path, PathBuf};

    fn setup(root: &Path, conf: Option<&str>) -> (Locations, PathBuf, PathBuf) {
        let at = |name: &str| root.join(name);
        let locations = Locations { home: root.into(), config: at("config"), data: at("data"), cache: at("cache"), state: at("state") };
        let theme = at("config/btop/themes/mandara.theme");
        std::fs::create_dir_all(theme.parent().unwrap()).unwrap();
        std::fs::write(&theme, "theme[main_bg]=\"#000000\"\n").unwrap();
        let path = at("config/btop/btop.conf");
        if let Some(conf) = conf {
            std::fs::write(&path, conf).unwrap();
        }
        (locations, theme, path)
    }

    fn select(locations: &Locations, theme: &Path) {
        post_action::run("btop-theme", "btop", &[theme.into()], locations).unwrap();
    }

    /// The first lines btop 1.4 writes itself.
    const CONF: &str = "#? Config file for btop v.1.4.5\n\n#* Name of a btop++/bpytop/bashtop formatted \".theme\" file, \"Default\" and \"TTY\" for builtin themes.\n#* Themes should be placed in \"../share/btop/themes\" relative to binary or \"$HOME/.config/btop/themes\"\ncolor_theme = \"Default\"\n\n#* If the theme set background should be shown.\ntheme_background = True\n";

    #[test]
    fn the_theme_is_selected_and_the_earlier_one_comes_back() {
        let root = tempfile::tempdir().unwrap();
        let (locations, theme, conf) = setup(root.path(), Some(CONF));
        select(&locations, &theme);
        assert_eq!(std::fs::read_to_string(&conf).unwrap(), CONF.replace("color_theme = \"Default\"", "color_theme=\"mandara\""));
        // btop writes the file again in its own style: still Mandara's line.
        std::fs::write(&conf, CONF.replace("Default\"\n\n", "mandara\"\n\n").replace("True", "False")).unwrap();
        select(&locations, &theme);
        post_action::undo("btop", &locations).unwrap();
        let back = std::fs::read_to_string(&conf).unwrap();
        assert!(back.contains("\ncolor_theme=\"Default\"\n") && back.contains("theme_background = False"), "{back}");
    }

    #[test]
    fn a_theme_picked_in_btop_later_stays() {
        let root = tempfile::tempdir().unwrap();
        let (locations, theme, conf) = setup(root.path(), Some(CONF));
        select(&locations, &theme);
        let picked = CONF.replace("color_theme = \"Default\"", "color_theme = \"nord\"");
        std::fs::write(&conf, &picked).unwrap();
        select(&locations, &theme);
        assert_eq!(std::fs::read_to_string(&conf).unwrap(), picked, "the next palette change");
        post_action::undo("btop", &locations).unwrap();
        assert_eq!(std::fs::read_to_string(&conf).unwrap(), picked, "switched off");
        // Switched on again: Mandara's once more.
        select(&locations, &theme);
        assert!(std::fs::read_to_string(&conf).unwrap().contains("color_theme=\"mandara\""));
    }

    #[test]
    fn a_btop_that_never_ran_starts_with_the_theme() {
        let root = tempfile::tempdir().unwrap();
        let (locations, theme, conf) = setup(root.path(), None);
        select(&locations, &theme);
        assert_eq!(std::fs::read_to_string(&conf).unwrap(), "color_theme=\"mandara\"\n");
        post_action::undo("btop", &locations).unwrap();
        assert!(!conf.exists());
    }
}
