//! Diagnose the selected icon theme without changing the user's choice.

use mandara_config::ShellConfig;
use mandara_i18n::{t, tf};
use mandara_ui::icon_theme;

use super::{Health, Roots};

pub(super) fn check(roots: &Roots) -> Health {
    // A value elsewhere in the file this version can't read doesn't hide the theme.
    let config = std::fs::read_to_string(roots.config_file()).ok().and_then(|text| mandara_config::salvage::salvage(&text, None).ok()).map_or_else(ShellConfig::default, |read| read.config);
    selected(config.appearance.icon_theme.as_deref())
}

pub(super) fn selected(theme: Option<&str>) -> Health {
    inspect(theme, icon_theme::desktop_icon_theme(), icon_theme::theme_installed)
}

/// Whether Mandara's own set is there, whatever theme is in use.
pub(super) fn standard_check(installed: bool) -> Health {
    let theme = [("theme", &mandara_services::icons::standard::name() as &dyn std::fmt::Display)];
    if installed { Health::Ok(tf("Icon theme {theme} is installed", &theme)) } else { Health::Warn(tf("{theme}, the icon set Mandara is made with, isn't installed", &theme)) }
}

/// An explicit theme wins; consult the desktop preference only when it is empty.
fn inspect(selected: Option<&str>, desktop: Option<String>, installed: impl FnOnce(&str) -> bool) -> Health {
    let theme = selected.filter(|name| !name.trim().is_empty()).or(desktop.as_deref());
    match theme {
        Some(theme) if installed(theme) => Health::Ok(tf("Icon theme {theme} is installed", &[("theme", &theme)])),
        Some(theme) => Health::Warn(tf("Icon theme {theme} is missing; install it or choose another in Themes → Icons", &[("theme", &theme)])),
        None => Health::Ok(t("No icon theme is selected; standard fallbacks are in use").into()),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Repair instructions reuse the translated navigation labels so users can follow them.
    #[test]
    fn repair_directions_use_the_navigation_labels_in_every_language() {
        for lang in mandara_i18n::Lang::ALL.into_iter().filter(|lang| *lang != mandara_i18n::Lang::En) {
            let text = std::fs::read_to_string(mandara_i18n::packs::source_catalog(lang)).unwrap();
            let catalog = mandara_i18n::Catalog::parse(&text).unwrap();
            let message = catalog.get("Icon theme {theme} is missing; install it or choose another in Themes → Icons").unwrap();
            for label in ["Themes", "Icons"] {
                assert!(message.contains(catalog.get(label).unwrap()), "{}: {label}", lang.code());
            }
        }
    }

    #[test]
    fn a_missing_icon_set_is_on_the_list_and_can_be_installed() {
        assert!(standard_check(true).is_ok());
        assert!(matches!(standard_check(false), Health::Warn(detail) if detail.contains("Colloid")));
        assert!(super::super::CheckId::ALL.contains(&super::super::CheckId::IconSet));
        assert_eq!(super::super::CheckId::IconSet.fix_label(), "Install");
        assert_eq!(super::super::standard_followups(), [["icons", "reload"]], "the shell draws them right away");
    }

    #[test]
    fn an_explicit_choice_takes_precedence_and_is_not_silently_replaced() {
        let health = inspect(Some("Missing"), Some("Installed".into()), |name| name == "Installed");
        assert!(matches!(health, Health::Warn(detail) if detail.contains("Missing")));
        assert!(inspect(None, Some("Installed".into()), |name| name == "Installed").is_ok());
        assert!(inspect(Some(""), None, |_| panic!("no theme selected")).is_ok());
    }

    #[test]
    fn a_missing_theme_check_and_repair_preserve_the_config() {
        let (_dir, roots) = super::super::tests::sandbox();
        let text = "[appearance]\nicon_theme = 'mandara-test-missing-theme-7c8946'\n";
        super::super::tests::write(&roots.config_file(), text);
        assert!(matches!(check(&roots), Health::Warn(detail) if detail.contains("mandara-test-missing-theme-7c8946")));
        assert!(super::super::fix_in(&roots, super::super::CheckId::Icons, &[], &std::sync::atomic::AtomicBool::new(false), &|_, _| {}).is_err());
        assert_eq!(std::fs::read_to_string(roots.config_file()).unwrap(), text);
    }
}
